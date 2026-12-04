-- Stored page count of a script (issue #106), so lists need not read and parse whole
-- bodies. NULL = not computed yet (a note in Ideas, or a row from before this column):
-- the backfill at startup (scripts::startup) fills it, and every statement that changes
-- `body` or `is_bit` writes it (core::fountain::Form::stored_pages).

ALTER TABLE scripts ADD COLUMN pages INTEGER;
