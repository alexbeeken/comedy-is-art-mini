-- Frozen copies of a script, so a cowriter's comments stay tied to the text they read.
CREATE TABLE script_snapshots (
  id         INTEGER PRIMARY KEY,
  script_id  INTEGER NOT NULL REFERENCES scripts(id) ON DELETE CASCADE,
  version    INTEGER NOT NULL,
  title      TEXT NOT NULL,
  body       TEXT NOT NULL,
  created_at TEXT NOT NULL,
  UNIQUE (script_id, version)
) STRICT;

-- The snapshot a cowriter code serves for each of its scripts.
CREATE TABLE guest_code_snapshots (
  guest_code_id INTEGER NOT NULL REFERENCES guest_codes(id) ON DELETE CASCADE,
  script_id     INTEGER NOT NULL REFERENCES scripts(id) ON DELETE CASCADE,
  snapshot_id   INTEGER NOT NULL REFERENCES script_snapshots(id) ON DELETE CASCADE,
  PRIMARY KEY (guest_code_id, script_id)
) STRICT;
CREATE INDEX guest_code_snapshots_snapshot ON guest_code_snapshots(snapshot_id);

ALTER TABLE comments ADD COLUMN snapshot_id INTEGER REFERENCES script_snapshots(id) ON DELETE SET NULL;
CREATE INDEX comments_snapshot ON comments(snapshot_id);
