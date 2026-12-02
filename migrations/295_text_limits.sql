-- Notes get room: observations, jokes, answers and cowriter comments go to 1,000 characters.
-- SQLite cannot alter a CHECK in place. Loosening one changes nothing on disk, so the
-- schema text is edited directly (the procedure sqlite.org documents for this case)
-- rather than rebuilding four tables that other tables point at.
PRAGMA writable_schema = ON;
UPDATE sqlite_schema SET sql = replace(sql, 'CHECK (length(text) <= 500)', 'CHECK (length(text) <= 1000)')
 WHERE type = 'table' AND name IN ('stickies', 'sticky_versions');
UPDATE sqlite_schema SET sql = replace(sql, 'CHECK (length(text) <= 255)', 'CHECK (length(text) <= 1000)')
 WHERE type = 'table' AND name IN ('answers', 'comments');
PRAGMA writable_schema = RESET;
