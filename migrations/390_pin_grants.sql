-- Auth: the PIN is asked once a day per device, not after every passkey.
--
-- A right PIN after a passkey leaves a grant: a long random token kept in the device's
-- `cia_pin` cookie, of which only the SHA-256 is stored here, tied to the passkey that
-- signed in. For 24 hours from the moment the PIN was typed (never extended), that
-- passkey, with user verification, signs in on that device without the PIN step.
-- Removing the passkey removes its grants; a wrong PIN, a new PIN or password, and
-- signing out everywhere remove them all.
CREATE TABLE pin_grants (
  token_hash BLOB PRIMARY KEY,
  passkey_id INTEGER NOT NULL REFERENCES passkeys(id) ON DELETE CASCADE,
  created_at TEXT NOT NULL,
  expires_at TEXT NOT NULL
) STRICT;

-- The passkey behind a pending session, so the PIN step knows whose grant to write.
ALTER TABLE sessions ADD COLUMN passkey_id INTEGER REFERENCES passkeys(id) ON DELETE SET NULL;
