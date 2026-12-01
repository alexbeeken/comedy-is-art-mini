-- Stage list: a per-joke shorthand and an optional slot length per set.
ALTER TABLE stickies ADD COLUMN shorthand TEXT CHECK (shorthand IS NULL OR length(shorthand) <= 40);
ALTER TABLE sets ADD COLUMN slot_seconds INTEGER CHECK (slot_seconds IS NULL OR slot_seconds BETWEEN 30 AND 14400);
