-- Core schema (SPEC section 6). Fixed: features add tables in their reserved 1NN file.
-- Timestamps are UTC ISO-8601 text; `day` columns are local dates 'YYYY-MM-DD'.

-- ---------------------------------------------------------------- auth

CREATE TABLE settings (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
) STRICT;

CREATE TABLE auth_owner (
  id         INTEGER PRIMARY KEY CHECK (id = 1),
  code_hash  BLOB NOT NULL,
  created_at TEXT NOT NULL
) STRICT;

CREATE TABLE passkeys (
  id            INTEGER PRIMARY KEY,
  credential_id BLOB NOT NULL UNIQUE,
  public_key    BLOB NOT NULL,
  sign_count    INTEGER NOT NULL DEFAULT 0,
  label         TEXT NOT NULL CHECK (length(label) <= 60),
  created_at    TEXT NOT NULL,
  last_used_at  TEXT
) STRICT;

CREATE TABLE guest_codes (
  id           INTEGER PRIMARY KEY,
  kind         TEXT NOT NULL CHECK (kind IN ('tech', 'cowriter', 'cast')),
  code_hash    BLOB NOT NULL UNIQUE,
  label        TEXT CHECK (length(label) <= 60),
  show_id      INTEGER REFERENCES shows(id) ON DELETE CASCADE,
  created_at   TEXT NOT NULL,
  expires_at   TEXT NOT NULL,
  revoked_at   TEXT,
  last_used_at TEXT
) STRICT;
CREATE INDEX guest_codes_show ON guest_codes(show_id);

CREATE TABLE sessions (
  token_hash    BLOB PRIMARY KEY,
  role          TEXT NOT NULL CHECK (role IN ('owner', 'tech', 'cowriter', 'cast')),
  guest_code_id INTEGER REFERENCES guest_codes(id) ON DELETE CASCADE,
  created_at    TEXT NOT NULL,
  expires_at    TEXT NOT NULL,
  last_seen_at  TEXT NOT NULL,
  CHECK ((role = 'owner') = (guest_code_id IS NULL))
) STRICT;
CREATE INDEX sessions_guest_code ON sessions(guest_code_id);

-- cowriter: the hand-picked scripts. cast: the default part per script.
CREATE TABLE guest_code_scripts (
  guest_code_id INTEGER NOT NULL REFERENCES guest_codes(id) ON DELETE CASCADE,
  script_id     INTEGER NOT NULL REFERENCES scripts(id) ON DELETE CASCADE,
  part          TEXT CHECK (length(part) <= 255),
  PRIMARY KEY (guest_code_id, script_id)
) STRICT;
CREATE INDEX guest_code_scripts_script ON guest_code_scripts(script_id);

-- Encrypted with data/secret.key (ChaCha20-Poly1305).
CREATE TABLE secrets (
  name       TEXT PRIMARY KEY,
  nonce      BLOB NOT NULL,
  ciphertext BLOB NOT NULL
) STRICT;

-- ---------------------------------------------------------------- stand-up

CREATE TABLE stickies (
  id               INTEGER PRIMARY KEY,
  kind             TEXT NOT NULL CHECK (kind IN ('observation', 'joke')),
  col              TEXT NOT NULL CHECK (col IN ('observation', 'joke', 'tightened', 'done')),
  text             TEXT NOT NULL CHECK (length(text) <= 500),
  position         REAL NOT NULL DEFAULT 0,
  day              TEXT NOT NULL,
  created_at       TEXT NOT NULL,
  updated_at       TEXT NOT NULL,
  archived_at      TEXT,
  source_answer_id INTEGER REFERENCES answers(id) ON DELETE SET NULL
) STRICT;
CREATE INDEX stickies_day ON stickies(day);
CREATE INDEX stickies_col ON stickies(col, position);

CREATE TABLE sticky_versions (
  id         INTEGER PRIMARY KEY,
  sticky_id  INTEGER NOT NULL REFERENCES stickies(id) ON DELETE CASCADE,
  day        TEXT NOT NULL,
  text       TEXT NOT NULL CHECK (length(text) <= 500),
  word_count INTEGER NOT NULL,
  created_at TEXT NOT NULL,
  UNIQUE (sticky_id, day)
) STRICT;
CREATE INDEX sticky_versions_day ON sticky_versions(day);

CREATE TABLE sets (
  id         INTEGER PRIMARY KEY,
  name       TEXT NOT NULL CHECK (length(name) <= 255),
  created_at TEXT NOT NULL
) STRICT;

CREATE TABLE set_items (
  set_id    INTEGER NOT NULL REFERENCES sets(id) ON DELETE CASCADE,
  sticky_id INTEGER NOT NULL REFERENCES stickies(id) ON DELETE CASCADE,
  position  REAL NOT NULL DEFAULT 0,
  PRIMARY KEY (set_id, sticky_id)
) STRICT;
CREATE INDEX set_items_sticky ON set_items(sticky_id);

-- ---------------------------------------------------------------- sketch

CREATE TABLE pitches (
  id               INTEGER PRIMARY KEY,
  text             TEXT NOT NULL CHECK (length(text) <= 255),
  col              TEXT NOT NULL CHECK (col IN ('ideas', 'legs', 'ready')),
  position         REAL NOT NULL DEFAULT 0,
  day              TEXT NOT NULL,
  created_at       TEXT NOT NULL,
  updated_at       TEXT NOT NULL,
  archived_at      TEXT,
  source_answer_id INTEGER REFERENCES answers(id) ON DELETE SET NULL
) STRICT;
CREATE INDEX pitches_day ON pitches(day);

CREATE TABLE scripts (
  id              INTEGER PRIMARY KEY,
  pitch_id        INTEGER REFERENCES pitches(id) ON DELETE SET NULL,
  title           TEXT NOT NULL CHECK (length(title) <= 255),
  body            TEXT NOT NULL DEFAULT '' CHECK (length(body) <= 100000),
  stage           TEXT NOT NULL CHECK (stage IN ('first', 'middle', 'final')),
  position        REAL NOT NULL DEFAULT 0,
  version         INTEGER NOT NULL DEFAULT 1,
  first_draft_day TEXT NOT NULL,
  finalized_day   TEXT,
  in_portfolio    INTEGER NOT NULL DEFAULT 0 CHECK (in_portfolio IN (0, 1)),
  created_at      TEXT NOT NULL,
  updated_at      TEXT NOT NULL,
  archived_at     TEXT
) STRICT;
CREATE INDEX scripts_pitch ON scripts(pitch_id);
CREATE INDEX scripts_first_draft_day ON scripts(first_draft_day);
CREATE INDEX scripts_finalized_day ON scripts(finalized_day);

-- One row per day a script was edited (the "N days" badge).
CREATE TABLE script_days (
  script_id INTEGER NOT NULL REFERENCES scripts(id) ON DELETE CASCADE,
  day       TEXT NOT NULL,
  PRIMARY KEY (script_id, day)
) STRICT;
CREATE INDEX script_days_day ON script_days(day);

CREATE TABLE shows (
  id         INTEGER PRIMARY KEY,
  name       TEXT NOT NULL CHECK (length(name) <= 255),
  show_day   TEXT,
  created_at TEXT NOT NULL
) STRICT;
CREATE INDEX shows_day ON shows(show_day);

CREATE TABLE show_scripts (
  show_id   INTEGER NOT NULL REFERENCES shows(id) ON DELETE CASCADE,
  script_id INTEGER NOT NULL REFERENCES scripts(id) ON DELETE CASCADE,
  position  REAL NOT NULL DEFAULT 0,
  PRIMARY KEY (show_id, script_id)
) STRICT;
CREATE INDEX show_scripts_script ON show_scripts(script_id);

CREATE TABLE comment_sessions (
  id            INTEGER PRIMARY KEY,
  guest_code_id INTEGER REFERENCES guest_codes(id) ON DELETE SET NULL,
  author        TEXT CHECK (length(author) <= 60),
  submitted_at  TEXT NOT NULL
) STRICT;
CREATE INDEX comment_sessions_guest_code ON comment_sessions(guest_code_id);

CREATE TABLE comments (
  id           INTEGER PRIMARY KEY,
  session_id   INTEGER NOT NULL REFERENCES comment_sessions(id) ON DELETE CASCADE,
  script_id    INTEGER NOT NULL REFERENCES scripts(id) ON DELETE CASCADE,
  quote        TEXT NOT NULL CHECK (length(quote) <= 1000),
  start_offset INTEGER NOT NULL,
  end_offset   INTEGER NOT NULL,
  text         TEXT NOT NULL CHECK (length(text) <= 255),
  resolved_at  TEXT
) STRICT;
CREATE INDEX comments_session ON comments(session_id);
CREATE INDEX comments_script ON comments(script_id);

CREATE TABLE memorizer_progress (
  script_id  INTEGER NOT NULL REFERENCES scripts(id) ON DELETE CASCADE,
  part       TEXT NOT NULL CHECK (length(part) <= 255),
  target     INTEGER NOT NULL,
  chunk      INTEGER NOT NULL,
  updated_at TEXT NOT NULL,
  PRIMARY KEY (script_id, part)
) STRICT;

-- ---------------------------------------------------------------- questions

CREATE TABLE questions (
  id         INTEGER PRIMARY KEY,
  text       TEXT NOT NULL UNIQUE CHECK (length(text) <= 255),
  builtin    INTEGER NOT NULL DEFAULT 0 CHECK (builtin IN (0, 1)),
  retired_at TEXT,
  created_at TEXT NOT NULL
) STRICT;

CREATE TABLE answers (
  id            INTEGER PRIMARY KEY,
  question_id   INTEGER REFERENCES questions(id) ON DELETE SET NULL,
  question_text TEXT NOT NULL CHECK (length(question_text) <= 255),
  text          TEXT NOT NULL CHECK (length(text) <= 255),
  day           TEXT NOT NULL,
  created_at    TEXT NOT NULL,
  promoted_to   TEXT CHECK (promoted_to IN ('observation', 'idea')),
  sticky_id     INTEGER REFERENCES stickies(id) ON DELETE SET NULL,
  pitch_id      INTEGER REFERENCES pitches(id) ON DELETE SET NULL
) STRICT;
CREATE INDEX answers_day ON answers(day);
CREATE INDEX answers_question ON answers(question_id);
CREATE INDEX answers_sticky ON answers(sticky_id);
CREATE INDEX answers_pitch ON answers(pitch_id);

-- ---------------------------------------------------------------- timer and calendar

CREATE TABLE timer_sessions (
  id                INTEGER PRIMARY KEY,
  day               TEXT NOT NULL,
  started_at        TEXT NOT NULL,
  ended_at          TEXT,
  last_heartbeat_at TEXT NOT NULL,
  focus             TEXT NOT NULL CHECK (focus IN ('standup', 'sketch', 'improv', 'none')),
  seconds           INTEGER
) STRICT;
CREATE INDEX timer_sessions_day ON timer_sessions(day);
CREATE INDEX timer_sessions_running ON timer_sessions(ended_at) WHERE ended_at IS NULL;

CREATE TABLE events (
  id         INTEGER PRIMARY KEY,
  day        TEXT NOT NULL,
  kind       TEXT NOT NULL CHECK (kind IN ('performance', 'practice')),
  title      TEXT NOT NULL CHECK (length(title) <= 255),
  minutes    INTEGER,
  focus      TEXT NOT NULL CHECK (focus IN ('standup', 'sketch', 'improv', 'none')),
  notes      TEXT NOT NULL DEFAULT '' CHECK (length(notes) <= 2000),
  planned    INTEGER NOT NULL DEFAULT 0 CHECK (planned IN (0, 1)),
  start_time TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
) STRICT;
CREATE INDEX events_day ON events(day);

-- weekday 0-6, 0 = Sunday
CREATE TABLE routine (
  id         INTEGER PRIMARY KEY,
  weekday    INTEGER NOT NULL CHECK (weekday BETWEEN 0 AND 6),
  start_time TEXT,
  title      TEXT NOT NULL CHECK (length(title) <= 255),
  minutes    INTEGER NOT NULL,
  focus      TEXT NOT NULL CHECK (focus IN ('standup', 'sketch', 'improv', 'none')),
  created_at TEXT NOT NULL
) STRICT;

CREATE TABLE activity (
  id     INTEGER PRIMARY KEY,
  day    TEXT NOT NULL,
  at     TEXT NOT NULL,
  kind   TEXT NOT NULL CHECK (kind IN ('sticky_added', 'joke_tightened', 'pitch_added', 'script_started',
           'script_edited', 'script_finalized', 'answer_saved', 'note_added', 'tape_note_added', 'memorized')),
  ref_id INTEGER,
  UNIQUE (day, kind, ref_id)
) STRICT;
-- UNIQUE treats NULLs as distinct; this keeps (day, kind, NULL) unique too.
CREATE UNIQUE INDEX activity_once ON activity(day, kind, ifnull(ref_id, -1));

-- ---------------------------------------------------------------- notes

CREATE TABLE folders (
  id        INTEGER PRIMARY KEY,
  name      TEXT NOT NULL CHECK (length(name) <= 255),
  parent_id INTEGER REFERENCES folders(id) ON DELETE CASCADE
) STRICT;
CREATE INDEX folders_parent ON folders(parent_id);

CREATE TABLE notes (
  id         INTEGER PRIMARY KEY,
  day        TEXT NOT NULL,
  title      TEXT CHECK (length(title) <= 255),
  body       TEXT NOT NULL CHECK (length(body) <= 20000),
  folder_id  INTEGER REFERENCES folders(id) ON DELETE SET NULL,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
) STRICT;
CREATE INDEX notes_day ON notes(day);
CREATE INDEX notes_folder ON notes(folder_id);

CREATE TABLE tags (
  id   INTEGER PRIMARY KEY,
  name TEXT NOT NULL UNIQUE CHECK (length(name) <= 60)
) STRICT;

CREATE TABLE note_tags (
  note_id INTEGER NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
  tag_id  INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
  PRIMARY KEY (note_id, tag_id)
) STRICT;
CREATE INDEX note_tags_tag ON note_tags(tag_id);

-- External-content FTS5 index over notes(title, body); rowid = notes.id.
CREATE VIRTUAL TABLE notes_fts USING fts5(title, body, content = 'notes', content_rowid = 'id');

CREATE TRIGGER notes_fts_insert AFTER INSERT ON notes BEGIN
  INSERT INTO notes_fts(rowid, title, body) VALUES (new.id, new.title, new.body);
END;
CREATE TRIGGER notes_fts_delete AFTER DELETE ON notes BEGIN
  INSERT INTO notes_fts(notes_fts, rowid, title, body) VALUES ('delete', old.id, old.title, old.body);
END;
CREATE TRIGGER notes_fts_update AFTER UPDATE ON notes BEGIN
  INSERT INTO notes_fts(notes_fts, rowid, title, body) VALUES ('delete', old.id, old.title, old.body);
  INSERT INTO notes_fts(rowid, title, body) VALUES (new.id, new.title, new.body);
END;

-- ---------------------------------------------------------------- tape

CREATE TABLE tapes (
  id         INTEGER PRIMARY KEY,
  youtube_id TEXT NOT NULL CHECK (length(youtube_id) <= 32),
  title      TEXT NOT NULL CHECK (length(title) <= 255),
  day        TEXT NOT NULL,
  created_at TEXT NOT NULL
) STRICT;
CREATE INDEX tapes_day ON tapes(day);

CREATE TABLE tape_notes (
  id         INTEGER PRIMARY KEY,
  tape_id    INTEGER NOT NULL REFERENCES tapes(id) ON DELETE CASCADE,
  seconds    INTEGER NOT NULL,
  text       TEXT NOT NULL CHECK (length(text) <= 1000),
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
) STRICT;
CREATE INDEX tape_notes_tape ON tape_notes(tape_id, seconds);
