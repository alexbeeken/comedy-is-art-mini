-- Bits: a sketch card past Ideas can be a bit (one person, plain text) instead of a
-- formatted script. `body` is stored verbatim in both forms; `is_bit` only says how it is
-- read (core::fountain::Form). A snapshot keeps the form its text had when it was taken.
-- Columns are added, never rebuilt.

ALTER TABLE scripts ADD COLUMN is_bit INTEGER NOT NULL DEFAULT 0 CHECK (is_bit IN (0, 1));
ALTER TABLE script_snapshots ADD COLUMN is_bit INTEGER NOT NULL DEFAULT 0 CHECK (is_bit IN (0, 1));
