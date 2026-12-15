-- Free-text tags on stand-up stickies (observations and jokes). A tag is just its
-- normalized text (trimmed, lowercase, at most 30 characters); it exists while a sticky
-- carries it. Filtering by several tags means a sticky must carry all of them.
CREATE TABLE sticky_tags (
  sticky_id INTEGER NOT NULL REFERENCES stickies(id) ON DELETE CASCADE,
  tag       TEXT NOT NULL CHECK (length(tag) BETWEEN 1 AND 30),
  PRIMARY KEY (sticky_id, tag)
) STRICT, WITHOUT ROWID;
CREATE INDEX sticky_tags_tag ON sticky_tags(tag, sticky_id);
