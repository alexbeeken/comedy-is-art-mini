-- The streak counts days on which a sticky or sketch card was created, edited or moved.
-- Created and moved days are already stored (stickies.day, scripts.pitch_day, card_moves),
-- and so are edited days for stickies (sticky_versions) and scripts (script_days). This
-- adds the one missing piece: the days a sketch idea (a note) had its text changed.
CREATE TABLE note_days (
  script_id INTEGER NOT NULL REFERENCES scripts(id) ON DELETE CASCADE,
  day       TEXT NOT NULL,
  PRIMARY KEY (script_id, day)
) STRICT, WITHOUT ROWID;
CREATE INDEX note_days_day ON note_days(day);
-- The other sources already have an index by day (stickies_day, scripts_pitch_day,
-- card_moves_day, sticky_versions_day, script_days_day).
