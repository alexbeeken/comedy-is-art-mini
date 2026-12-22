-- A sticky whose text is changed moves to the top of its column and counts as being
-- worked on that day: the board's bundles file it under the day of its last text change
-- (this column) instead of the day it was written. NULL = never changed since written.
-- `day` itself stays the day it was written (the ideas wall, the calendar's tallies).
ALTER TABLE stickies ADD COLUMN edited_day TEXT;
