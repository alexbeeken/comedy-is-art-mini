-- Calendar log kinds: 'practice' becomes 'writing', 'performance' becomes 'performing'.
-- Only events stores a kind (routine has none). SQLite cannot alter a CHECK in place, so the
-- schema text is edited directly, as in 295, rather than rebuilding the table. RESET reloads
-- the schema, so the row updates below are checked against the new CHECK. Every other
-- column is untouched.
PRAGMA writable_schema = ON;
UPDATE sqlite_schema
   SET sql = replace(sql, 'CHECK (kind IN (''performance'', ''practice''))', 'CHECK (kind IN (''performing'', ''writing''))')
 WHERE type = 'table' AND name = 'events';
PRAGMA writable_schema = RESET;
UPDATE events SET kind = 'writing' WHERE kind = 'practice';
UPDATE events SET kind = 'performing' WHERE kind = 'performance';
