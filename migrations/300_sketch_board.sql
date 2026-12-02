-- One sketch board from idea to finished script (issue #80): Ideas, Legs, Drafts hell, Ready.
--
-- Every card is one `scripts` row for its whole life. While it sits in Ideas it is a note:
-- `is_note = 1`, the whole note text in `body`, `title` empty. Its versions, comments,
-- snapshots, guest shares, show places and edit days stay attached to the same row,
-- dormant, and come back when it moves to Legs. The existing `stage` keeps its meaning
-- for scripts (first = Legs, middle = Drafts hell, final = Ready), so scripts need no
-- data change. `col` is derived and never written.
--
-- Columns are added, never rebuilt: rebuilding `scripts` with foreign keys on would
-- cascade-delete its comments, days and show places. Nothing is deleted here; the old
-- `pitches` rows stay as they were and are no longer read.

ALTER TABLE scripts ADD COLUMN is_note INTEGER NOT NULL DEFAULT 0
  CHECK (is_note IN (0, 1) AND (is_note = 0 OR stage = 'first'));

ALTER TABLE scripts ADD COLUMN col TEXT GENERATED ALWAYS AS (
  CASE
    WHEN is_note = 1 THEN 'ideas'
    WHEN stage = 'first' THEN 'legs'
    WHEN stage = 'middle' THEN 'drafts'
    ELSE 'ready'
  END) VIRTUAL;

-- The local day the card was pitched (the /ideas wall lists cards by it). NULL for
-- scripts that never were a pitch.
ALTER TABLE scripts ADD COLUMN pitch_day TEXT;

-- The text guests keep seeing after a script leaves Ready, until it is Ready again.
ALTER TABLE scripts ADD COLUMN ready_snapshot_id INTEGER
  REFERENCES script_snapshots(id) ON DELETE SET NULL;

CREATE INDEX scripts_pitch_day ON scripts(pitch_day);

-- A pitch already linked to a script collapses into that script's card.
UPDATE scripts
   SET pitch_day = (SELECT p.day FROM pitches p WHERE p.id = scripts.pitch_id)
 WHERE pitch_id IS NOT NULL;

-- Pitches in Ideas with no script stay notes in Ideas (archived ones stay archived).
INSERT INTO scripts (pitch_id, title, body, stage, is_note, position, version,
                     first_draft_day, pitch_day, created_at, updated_at, archived_at)
SELECT p.id, '', p.text, 'first', 1, p.position, 1,
       p.day, p.day, p.created_at, p.updated_at, p.archived_at
  FROM pitches p
 WHERE p.col = 'ideas'
   AND NOT EXISTS (SELECT 1 FROM scripts s WHERE s.pitch_id = p.id);

-- Pitches in Legs or Ready with no script become scripts in Legs: title = the pitch text,
-- empty body, placed after the scripts already in Legs (Legs pitches first, then Ready).
INSERT INTO scripts (pitch_id, title, body, stage, is_note, position, version,
                     first_draft_day, pitch_day, created_at, updated_at, archived_at)
SELECT p.id, p.text, '', 'first', 0,
       (SELECT COALESCE(MAX(position), 0) FROM scripts WHERE stage = 'first' AND is_note = 0)
         + row_number() OVER (ORDER BY CASE p.col WHEN 'legs' THEN 0 ELSE 1 END, p.position, p.id),
       1, p.day, p.day, p.created_at, p.updated_at, p.archived_at
  FROM pitches p
 WHERE p.col IN ('legs', 'ready')
   AND NOT EXISTS (SELECT 1 FROM scripts s WHERE s.pitch_id = p.id);
