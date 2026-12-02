-- Bounded lists (issue #85): indexes for keyset paging. Indexes only; no data changes.

-- Board columns, ordered by (position, id), live cards only.
CREATE INDEX IF NOT EXISTS stickies_board ON stickies(col, position, id) WHERE archived_at IS NULL;
CREATE INDEX IF NOT EXISTS scripts_board ON scripts(col, position, id) WHERE archived_at IS NULL;

-- The ideas wall for one day, newest first, and the "Earlier walls" day list.
CREATE INDEX IF NOT EXISTS stickies_wall ON stickies(day, created_at, id) WHERE archived_at IS NULL;
CREATE INDEX IF NOT EXISTS scripts_wall ON scripts(pitch_day, created_at, id)
  WHERE archived_at IS NULL AND pitch_day IS NOT NULL;

-- The archive, newest first.
CREATE INDEX IF NOT EXISTS stickies_archived ON stickies(archived_at, id) WHERE archived_at IS NOT NULL;
CREATE INDEX IF NOT EXISTS scripts_archived ON scripts(archived_at, id) WHERE archived_at IS NOT NULL;

-- Owner comment sessions on a script, newest first.
CREATE INDEX IF NOT EXISTS comment_sessions_submitted ON comment_sessions(submitted_at, id);
