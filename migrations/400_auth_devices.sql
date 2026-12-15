-- Auth: devices the owner has been signed in on.
--
-- The password field is public, so anyone can start the password lock. A device that
-- has held an owner session keeps a long random token in its `cia_device` cookie, of
-- which only the SHA-256 is stored here, and its wrong passwords are counted here
-- instead of against the shared lock in `auth_secrets`. A stranger's wrong guesses
-- therefore cannot keep the owner's own devices from using the password, and each
-- device still gets the same hour-per-failure lock.
-- Signing out everywhere, a new password and `reset-code` forget every device.
CREATE TABLE auth_devices (
  token_hash   BLOB PRIMARY KEY,
  created_at   TEXT NOT NULL,
  failures     INTEGER NOT NULL DEFAULT 0,
  locked_until TEXT
) STRICT;
