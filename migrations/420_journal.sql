-- One free-text journal page per local day ('YYYY-MM-DD', the server's local date, as core::time::today()).
-- Only today's page can be written; a day is final once it has passed.
CREATE TABLE journal_entries (
  day        TEXT PRIMARY KEY,
  body       TEXT NOT NULL,
  updated_at TEXT NOT NULL
) STRICT, WITHOUT ROWID;
