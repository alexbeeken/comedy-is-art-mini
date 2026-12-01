-- Google Calendar push queue. One row per thing pushed, keyed by (kind, ref):
--   kind 'event'   ref = events.id   (planned items and performances)
--   kind 'routine' ref = routine.id  (weekly recurring event)
--   kind 'day'     ref = YYYY-MM-DD  (all-day summary of timer minutes for a past day)
-- `payload` is the Google event body we want, `hash` its SHA-256, `gid` the event id we
-- chose (Google accepts client ids, so a crash between create and save cannot duplicate).
CREATE TABLE google_sync (
  kind            TEXT NOT NULL CHECK (kind IN ('event', 'routine', 'day')),
  ref             TEXT NOT NULL,
  hash            TEXT NOT NULL,
  payload         TEXT NOT NULL,
  gid             TEXT NOT NULL,
  state           TEXT NOT NULL CHECK (state IN ('pending', 'synced', 'delete')),
  remote          INTEGER NOT NULL DEFAULT 0 CHECK (remote IN (0, 1)),
  attempts        INTEGER NOT NULL DEFAULT 0,
  next_attempt_at TEXT NOT NULL,
  last_error      TEXT,
  updated_at      TEXT NOT NULL,
  PRIMARY KEY (kind, ref)
) STRICT;
CREATE INDEX google_sync_due ON google_sync(state, next_attempt_at);
