-- The Notes feature was removed. Databases created before that still have its tables,
-- so drop them here (001_core.sql no longer creates them, and is not re-run).
-- Old 'note_added' activity rows would no longer be understood by the calendar.
DROP TRIGGER IF EXISTS notes_fts_insert;
DROP TRIGGER IF EXISTS notes_fts_delete;
DROP TRIGGER IF EXISTS notes_fts_update;
DROP TABLE IF EXISTS notes_fts;
DROP TABLE IF EXISTS note_tags;
DROP TABLE IF EXISTS notes;
DROP TABLE IF EXISTS tags;
DROP TABLE IF EXISTS folders;
DELETE FROM activity WHERE kind = 'note_added';
