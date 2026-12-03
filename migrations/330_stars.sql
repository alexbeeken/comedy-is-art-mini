-- Starred stickies: a favourite mark on stand-up stickies and sketch cards. It stays with
-- the row through moves, archive and restore. Columns are added, never rebuilt.

ALTER TABLE stickies ADD COLUMN starred INTEGER NOT NULL DEFAULT 0 CHECK (starred IN (0, 1));
ALTER TABLE scripts ADD COLUMN starred INTEGER NOT NULL DEFAULT 0 CHECK (starred IN (0, 1));
