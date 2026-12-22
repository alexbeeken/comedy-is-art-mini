-- Auth: the owner's PIN (asked after every passkey) and backup password, with their
-- lock state.
--
-- `failures` counts wrong tries in a row; each one locks that secret for that many
-- hours (`locked_until`, UTC). A right entry clears both.
CREATE TABLE auth_secrets (
  kind         TEXT PRIMARY KEY CHECK (kind IN ('password', 'pin')),
  salt         BLOB NOT NULL,
  hash         BLOB NOT NULL,
  mem_kib      INTEGER NOT NULL,
  passes       INTEGER NOT NULL,
  failures     INTEGER NOT NULL DEFAULT 0,
  locked_until TEXT,
  updated_at   TEXT NOT NULL
) STRICT;

-- The one passkey made in the Android app (the PIN follows every passkey, this one too).
ALTER TABLE passkeys ADD COLUMN phone INTEGER NOT NULL DEFAULT 0;

-- A sign-in that still owes a step: the PIN after a passkey, or finishing setup
-- (choosing the password or PIN the owner lacks). Such a session opens nothing but
-- that step's page.
ALTER TABLE sessions ADD COLUMN pending TEXT CHECK (pending IN ('pin', 'finish'));
