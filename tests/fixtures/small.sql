-- Small fixture (issue #85): a few rows in every list, fewer than one page each. Pages
-- rendered from it must look the same before and after paging was added.

BEGIN;

WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 24)
INSERT INTO stickies (kind, col, text, position, day, created_at, updated_at, archived_at)
SELECT CASE WHEN i % 2 = 0 THEN 'observation' ELSE 'joke' END,
       CASE i % 4 WHEN 0 THEN 'observation' WHEN 1 THEN 'joke' WHEN 2 THEN 'tightened' ELSE 'done' END,
       'Small sticky ' || i, i,
       date('2026-11-01', '+' || (i % 6) || ' days'),
       strftime('%Y-%m-%dT%H:%M:%SZ', '2026-11-01 12:00:00', '+' || (i % 6) || ' days', '+' || i || ' minutes'),
       '2026-11-10T12:00:00Z',
       CASE WHEN i % 8 = 0 THEN strftime('%Y-%m-%dT%H:%M:%SZ', '2026-11-20 12:00:00', '+' || (i % 3) || ' days', '+' || i || ' minutes') END
FROM n;
INSERT INTO stickies (kind, col, text, position, day, created_at, updated_at)
VALUES ('observation', 'observation', 'Today one', 100, date('now', 'localtime'), strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-2 minutes'), '2026-11-10T12:00:00Z'),
       ('joke', 'joke', 'Today two', 101, date('now', 'localtime'), strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-1 minutes'), '2026-11-10T12:00:00Z');

INSERT INTO sets (name, created_at) VALUES ('Open mic five', '2025-01-01T20:00:00Z');
INSERT INTO set_items (set_id, sticky_id, position) VALUES (1, 3, 1), (1, 7, 2);

WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 16)
INSERT INTO scripts (title, body, stage, is_note, position, version, first_draft_day, finalized_day,
                     in_portfolio, created_at, updated_at, archived_at, pitch_day)
SELECT CASE WHEN c = 'ideas' THEN '' ELSE 'Sketch ' || i END,
       CASE WHEN c = 'ideas' THEN 'Idea ' || i || char(10) || 'More text here.'
            ELSE 'INT. GYM - NIGHT' || char(10) || char(10) || 'GHOST' || char(10) || 'Line ' || i || '.' END,
       CASE c WHEN 'drafts' THEN 'middle' WHEN 'ready' THEN 'final' ELSE 'first' END,
       CASE WHEN c = 'ideas' THEN 1 ELSE 0 END,
       i, 1, date('2026-11-01', '+' || (i % 5) || ' days'),
       CASE WHEN c = 'ready' THEN '2026-11-09' END,
       CASE WHEN c = 'ready' THEN 1 ELSE 0 END,
       strftime('%Y-%m-%dT%H:%M:%SZ', '2026-11-01 10:00:00', '+' || i || ' hours'),
       '2026-11-10T12:00:00Z',
       CASE WHEN i % 7 = 0 THEN strftime('%Y-%m-%dT%H:%M:%SZ', '2026-11-21 09:00:00', '+' || i || ' minutes') END,
       CASE WHEN c = 'ideas' THEN date('2026-11-01', '+' || (i % 5) || ' days') WHEN i = 13 THEN date('now', 'localtime') END
FROM (SELECT i, CASE i % 4 WHEN 1 THEN 'ideas' WHEN 2 THEN 'legs' WHEN 3 THEN 'drafts' ELSE 'ready' END AS c FROM n);
INSERT INTO script_days (script_id, day) VALUES (2, '2026-11-02'), (2, '2026-11-03'), (4, '2026-11-04');

INSERT INTO shows (name, show_day, created_at) VALUES ('Friday show', '2026-12-20', '2026-11-01T00:00:00Z');
INSERT INTO show_scripts (show_id, script_id, position) VALUES (1, 4, 1), (1, 8, 2), (1, 3, 3);

INSERT INTO guest_codes (kind, code_hash, label, show_id, created_at, expires_at, revoked_at, last_used_at)
VALUES ('tech', randomblob(32), NULL, 1, '2026-11-01T00:00:00Z', '2099-01-01T00:00:00Z', NULL, NULL),
       ('cast', randomblob(32), 'Sam', 1, '2026-11-02T00:00:00Z', '2026-11-05T00:00:00Z', NULL, '2026-11-03T00:00:00Z'),
       ('cowriter', randomblob(32), NULL, NULL, '2026-11-03T00:00:00Z', '2026-11-04T00:00:00Z', '2026-11-03T05:00:00Z', NULL);
INSERT INTO guest_code_scripts (guest_code_id, script_id, part) VALUES (2, 4, 'GHOST'), (3, 4, NULL), (3, 2, NULL);

INSERT INTO comment_sessions (guest_code_id, author, submitted_at)
VALUES (3, 'Sam', '2026-11-03T04:00:00Z'), (3, NULL, '2026-11-03T04:30:00Z');
INSERT INTO comments (session_id, script_id, quote, start_offset, end_offset, text)
VALUES (1, 4, 'GHOST', 18, 23, 'Funny name'), (1, 4, 'Line', 24, 28, 'Cut this'), (2, 4, 'GYM', 5, 8, 'Where?');

WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 9)
INSERT INTO answers (question_id, question_text, text, day, created_at, promoted_to)
SELECT NULL, 'What did you notice?', 'Answer ' || i,
       date('2026-11-01', '+' || (i % 4) || ' days'),
       strftime('%Y-%m-%dT%H:%M:%SZ', '2026-11-01 12:00:00', '+' || (i % 4) || ' days', '+' || i || ' minutes'),
       CASE i % 3 WHEN 0 THEN 'observation' WHEN 1 THEN 'idea' END
FROM n;

WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 12)
INSERT INTO timer_sessions (day, started_at, ended_at, last_heartbeat_at, focus, seconds)
SELECT date('now', 'localtime', '-' || (i % 6) || ' days'),
       strftime('%Y-%m-%dT%H:%M:%SZ', date('now', 'localtime', '-' || (i % 6) || ' days'), '+' || (8 + i % 3) || ' hours'),
       strftime('%Y-%m-%dT%H:%M:%SZ', date('now', 'localtime', '-' || (i % 6) || ' days'), '+' || (8 + i % 3) || ' hours', '+25 minutes'),
       strftime('%Y-%m-%dT%H:%M:%SZ', date('now', 'localtime', '-' || (i % 6) || ' days'), '+' || (8 + i % 3) || ' hours', '+25 minutes'),
       CASE i % 4 WHEN 0 THEN 'standup' WHEN 1 THEN 'sketch' WHEN 2 THEN 'improv' ELSE 'none' END,
       1500
FROM n;
INSERT INTO events (day, kind, title, minutes, focus, notes, planned, start_time, created_at, updated_at)
VALUES (date('now', 'localtime', '-2 days'), 'performance', 'Open mic', 5, 'standup', '', 0, '20:00', '2026-11-01T00:00:00Z', '2026-11-01T00:00:00Z');
INSERT INTO activity (day, at, kind, ref_id)
SELECT day, created_at, 'sticky_added', id FROM stickies;

INSERT INTO tapes (youtube_id, title, day, created_at)
VALUES ('dQw4w9WgXcQ', 'Cellar set', '2026-11-02', '2026-11-02T00:00:00Z'),
       ('dQw4w9WgXcQ', 'Club set', '2026-11-02', '2026-11-02T01:00:00Z'),
       ('dQw4w9WgXcQ', 'Bar set', '2026-11-05', '2026-11-05T00:00:00Z');
INSERT INTO tape_notes (tape_id, seconds, text, created_at, updated_at)
VALUES (1, 10, 'Laugh', '2026-11-02T00:00:00Z', '2026-11-02T00:00:00Z'),
       (1, 40, 'Pause', '2026-11-02T00:00:00Z', '2026-11-02T00:00:00Z');

COMMIT;
