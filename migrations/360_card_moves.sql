-- Movement: one row each time a card goes to a different column on either board. The
-- calendar counts them per day ("movement"), so a day spent working ideas forward shows
-- even with no timer session and no logged practice.
CREATE TABLE card_moves (
  id       INTEGER PRIMARY KEY,
  day      TEXT NOT NULL,
  at       TEXT NOT NULL,
  board    TEXT NOT NULL CHECK (board IN ('standup', 'sketch')),
  card_id  INTEGER NOT NULL,
  from_col TEXT NOT NULL,
  to_col   TEXT NOT NULL
) STRICT;
CREATE INDEX card_moves_day ON card_moves(day);

-- History: the three moves the activity log already recorded (once per card per day).
INSERT INTO card_moves (day, at, board, card_id, from_col, to_col)
SELECT day, at,
       CASE kind WHEN 'joke_tightened' THEN 'standup' ELSE 'sketch' END,
       ref_id,
       CASE kind WHEN 'joke_tightened' THEN 'joke' WHEN 'script_started' THEN 'ideas' ELSE 'drafts' END,
       CASE kind WHEN 'joke_tightened' THEN 'tightened' WHEN 'script_started' THEN 'legs' ELSE 'ready' END
  FROM activity
 WHERE kind IN ('joke_tightened', 'script_started', 'script_finalized') AND ref_id IS NOT NULL;
