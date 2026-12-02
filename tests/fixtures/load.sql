-- Load fixture (issue #85): about three years of heavy daily use, for measuring page size
-- and server time. Run by `tests/load.rs` (ignored by default) on a migrated database:
--
--   cargo test --release --test load -- --ignored --nocapture
--
-- or applied by hand to a migrated database: `sqlite3 data/comedy.db < tests/fixtures/load.sql`.
-- Dates are relative to the local "now", so the newest rows are today.
--
--   20,150 stickies over 1,095 days (150 of them today), 1,600 of them archived
--   900 sketch cards: 500 on the board (Ideas 200, Legs 120, Drafts hell 100, Ready 80),
--     400 archived; 30 pitched today
--   3,000 answers, 3,300 timer sessions, 400 events, activity rows for every sticky,
--   200 tapes with 2,000 notes, 300 guest codes, 60 shows, 5 sets,
--   200 comment sessions with 1,000 comments on one script

PRAGMA foreign_keys = OFF;
BEGIN;

-- ---------------------------------------------------------------- stand-up

WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 20000)
INSERT INTO stickies (kind, col, text, position, day, created_at, updated_at, archived_at)
SELECT CASE WHEN i % 5 < 3 THEN 'observation' ELSE 'joke' END,
       CASE WHEN i % 10 < 4 THEN 'observation' WHEN i % 10 < 6 THEN 'joke'
            WHEN i % 10 < 8 THEN 'tightened' ELSE 'done' END,
       'Sticky ' || i || ': why does every gym have a mirror wall but no clock you can trust? '
         || substr('The landlord texts in all caps and signs off with a wink, which is worse.', 1, 20 + i % 50),
       i,
       date('now', 'localtime', '-' || (1 + i % 1095) || ' days'),
       strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-' || (1 + i % 1095) || ' days', '-' || (i % 600) || ' minutes'),
       strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-' || (1 + i % 1095) || ' days'),
       CASE WHEN i % 25 = 0 OR (i % 50 = 1 AND i < 2000)
            THEN strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-' || (i % 700) || ' days', '-' || (i % 300) || ' minutes') END
FROM n;

-- Today: a big day on the wall (150 stickies).
WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 150)
INSERT INTO stickies (kind, col, text, position, day, created_at, updated_at)
SELECT CASE WHEN i % 3 = 0 THEN 'joke' ELSE 'observation' END,
       CASE WHEN i % 3 = 0 THEN 'joke' ELSE 'observation' END,
       'Today ' || i || ': the self-checkout said unexpected item in bagging area and meant me.',
       20000 + i,
       date('now', 'localtime'),
       strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-' || (150 - i) || ' seconds'),
       strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-' || (150 - i) || ' seconds')
FROM n;

INSERT INTO activity (day, at, kind, ref_id)
SELECT day, created_at, 'sticky_added', id FROM stickies;

INSERT INTO sets (name, created_at)
VALUES ('Open mic five', '2025-01-01T20:00:00Z'), ('Club ten', '2025-02-01T20:00:00Z'),
       ('Late show', '2025-03-01T20:00:00Z'), ('Work in progress', '2025-04-01T20:00:00Z'),
       ('Best of', '2025-05-01T20:00:00Z');
INSERT INTO set_items (set_id, sticky_id, position)
SELECT 1 + (id % 5), id, id FROM stickies
 WHERE col IN ('tightened', 'done') AND archived_at IS NULL AND id % 40 = 7;

-- ---------------------------------------------------------------- sketch

-- Board cards: Ideas 200 (notes), Legs 120, Drafts hell 100, Ready 80; then 400 archived.
WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 900)
INSERT INTO scripts (title, body, stage, is_note, position, version, first_draft_day, finalized_day,
                     in_portfolio, created_at, updated_at, archived_at, pitch_day)
SELECT CASE WHEN c = 'ideas' THEN '' ELSE 'Sketch ' || i || ': Gym for ghosts' END,
       CASE WHEN c = 'ideas'
            THEN 'Idea ' || i || ': a gym for ghosts' || char(10) || 'They lift nothing and still skip leg day. The trainer is a poltergeist.'
            ELSE 'INT. GYM - NIGHT' || char(10) || char(10)
                 || replace(hex(zeroblob(8 + i % 30)), '00',
                      'A GHOST lifts a dumbbell that is not there.' || char(10) || char(10)
                      || 'GHOST' || char(10) || 'I never skip leg day. I have no legs.' || char(10) || char(10)
                      || 'TRAINER' || char(10) || '(sighing)' || char(10) || 'Again. From the top.' || char(10) || char(10))
       END,
       CASE c WHEN 'drafts' THEN 'middle' WHEN 'ready' THEN 'final' ELSE 'first' END,
       CASE WHEN c = 'ideas' THEN 1 ELSE 0 END,
       i,
       1 + i % 7,
       date('now', 'localtime', '-' || (i % 1095) || ' days'),
       CASE WHEN c = 'ready' THEN date('now', 'localtime', '-' || (i % 300) || ' days') END,
       CASE WHEN c = 'ready' AND i % 2 = 0 THEN 1 ELSE 0 END,
       strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-' || (i % 1095) || ' days'),
       strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-' || (i % 1095) || ' days'),
       CASE WHEN i > 500 THEN strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-' || (i % 600) || ' days', '-' || i || ' minutes') END,
       CASE WHEN c = 'ideas' OR i % 3 = 0 THEN date('now', 'localtime', '-' || (i % 1095) || ' days') END
FROM (SELECT i, CASE WHEN (i - 1) % 500 < 200 THEN 'ideas' WHEN (i - 1) % 500 < 320 THEN 'legs'
                     WHEN (i - 1) % 500 < 420 THEN 'drafts' ELSE 'ready' END AS c FROM n);

-- 30 pitches today, newest first on the wall.
UPDATE scripts SET pitch_day = date('now', 'localtime'),
       created_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-' || id || ' seconds')
 WHERE id <= 30;

INSERT INTO script_days (script_id, day)
SELECT s.id, date('now', 'localtime', '-' || k.k || ' days')
  FROM scripts s, (SELECT 0 AS k UNION ALL SELECT 3 UNION ALL SELECT 9 UNION ALL SELECT 20) k
 WHERE s.is_note = 0;

WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 60)
INSERT INTO shows (name, show_day, created_at)
SELECT 'Show ' || i, date('now', 'localtime', '-' || (i * 15) || ' days'),
       strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-' || (i * 20) || ' days')
FROM n;
INSERT INTO show_scripts (show_id, script_id, position)
SELECT 1 + s.id % 60, s.id, s.id FROM scripts s WHERE s.archived_at IS NULL AND s.is_note = 0 AND s.id % 4 = 0;

-- 300 guest codes (tech, cast, cowriter), most expired.
WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 300)
INSERT INTO guest_codes (kind, code_hash, label, show_id, created_at, expires_at, revoked_at, last_used_at)
SELECT CASE i % 3 WHEN 0 THEN 'tech' WHEN 1 THEN 'cast' ELSE 'cowriter' END,
       randomblob(32),
       CASE WHEN i % 3 = 1 THEN 'Actor ' || i END,
       CASE WHEN i % 3 = 2 THEN NULL ELSE 1 + i % 60 END,
       strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-' || (i * 3) || ' days'),
       strftime('%Y-%m-%dT%H:%M:%SZ', 'now', printf('%+d days', 30 - i * 3)),
       CASE WHEN i % 7 = 0 THEN strftime('%Y-%m-%dT%H:%M:%SZ', 'now', printf('%+d days', 1 - i * 3)) END,
       strftime('%Y-%m-%dT%H:%M:%SZ', 'now', printf('%+d days', 2 - i * 3))
FROM n;
INSERT INTO guest_code_scripts (guest_code_id, script_id, part)
SELECT g.id, s.id, CASE WHEN g.kind = 'cast' THEN 'GHOST' END
  FROM guest_codes g, scripts s
 WHERE g.kind IN ('cowriter', 'cast') AND s.id IN (421, 422, 423) ;

-- 200 comment sessions with 5 comments each, all on one Ready script (id 421).
WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 200)
INSERT INTO comment_sessions (guest_code_id, author, submitted_at)
SELECT 3 * (1 + i % 100) - 1, 'Reader ' || i,
       strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-' || i || ' days')
FROM n;
WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1000)
INSERT INTO comments (session_id, script_id, quote, start_offset, end_offset, text)
SELECT 1 + i % 200, 421, 'A GHOST lifts', 18, 31, 'Comment ' || i || ': this beat lands, cut the second tag.'
FROM n;

-- ---------------------------------------------------------------- questions

WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 3000)
INSERT INTO answers (question_id, question_text, text, day, created_at, promoted_to)
SELECT NULL, 'What did you notice on the way here today?',
       'Answer ' || i || ': the bus driver waved at another bus driver like they were in a secret club.',
       date('now', 'localtime', '-' || (i % 1095) || ' days'),
       strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-' || (i % 1095) || ' days', '-' || (i % 500) || ' minutes'),
       CASE i % 4 WHEN 0 THEN 'observation' WHEN 1 THEN 'idea' END
FROM n;

-- ---------------------------------------------------------------- timer and calendar

WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 3300)
INSERT INTO timer_sessions (day, started_at, ended_at, last_heartbeat_at, focus, seconds)
SELECT date('now', 'localtime', '-' || (1 + i % 1100) || ' days'),
       strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-' || (1 + i % 1100) || ' days', '-' || (i % 3) || ' hours'),
       strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-' || (1 + i % 1100) || ' days', '-' || (i % 3) || ' hours', '+20 minutes'),
       strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-' || (1 + i % 1100) || ' days', '-' || (i % 3) || ' hours', '+20 minutes'),
       CASE i % 4 WHEN 0 THEN 'standup' WHEN 1 THEN 'sketch' WHEN 2 THEN 'improv' ELSE 'none' END,
       1200
FROM n;

WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 400)
INSERT INTO events (day, kind, title, minutes, focus, notes, planned, start_time, created_at, updated_at)
SELECT date('now', 'localtime', '-' || (i * 2 % 1095) || ' days'),
       CASE WHEN i % 3 = 0 THEN 'performance' ELSE 'practice' END,
       'Event ' || i, 30, 'standup', '', 0, '20:00',
       strftime('%Y-%m-%dT%H:%M:%SZ', 'now'), strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
FROM n;

INSERT INTO routine (weekday, start_time, title, minutes, focus, created_at)
VALUES (1, '09:00', 'Morning pages', 30, 'standup', '2025-01-01T00:00:00Z'),
       (3, '19:00', 'Open mic', 60, 'standup', '2025-01-01T00:00:00Z');

INSERT OR IGNORE INTO activity (day, at, kind, ref_id)
SELECT day, created_at, 'answer_saved', id FROM answers;

-- ---------------------------------------------------------------- tape

WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 200)
INSERT INTO tapes (youtube_id, title, day, created_at)
SELECT 'dQw4w9WgXcQ', 'Set at the Comedy Cellar #' || i,
       date('now', 'localtime', '-' || (i * 5) || ' days'),
       strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-' || (i * 5) || ' days')
FROM n;
WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000)
INSERT INTO tape_notes (tape_id, seconds, text, created_at, updated_at)
SELECT 1 + i % 200, i % 900, 'Note ' || i || ': laugh here, hold the pause longer.',
       strftime('%Y-%m-%dT%H:%M:%SZ', 'now'), strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
FROM n;

COMMIT;
PRAGMA foreign_keys = ON;
