-- Events revision 2. No sample, event or progress row is rewritten.
-- Only the bounds of each event are added. Overlapping events always
-- read the same moments, including those that arrive after a restart.
ALTER TABLE events ADD COLUMN from_ms INTEGER;
ALTER TABLE events ADD COLUMN to_ms INTEGER;
CREATE INDEX protected_ranges ON events(from_ms, to_ms) WHERE from_ms IS NOT NULL;

-- A machine usually has just a handful of distinct sets of sensors.
CREATE TABLE layouts (
    number INTEGER PRIMARY KEY AUTOINCREMENT,
    columns TEXT NOT NULL UNIQUE
) STRICT;

-- A NULL layout means the original JSON row. With a layout, body is the
-- boot id, levels holds little-endian doubles, and details, when present,
-- is zlib-compressed JSON of the other readings and busiest programs.
ALTER TABLE moments ADD COLUMN layout INTEGER REFERENCES layouts(number);
ALTER TABLE moments ADD COLUMN levels BLOB;
ALTER TABLE moments ADD COLUMN details BLOB;

CREATE INDEX by_layout ON moments(layout) WHERE layout IS NOT NULL;
CREATE TRIGGER release_layout AFTER DELETE ON moments WHEN OLD.layout IS NOT NULL
BEGIN
    DELETE FROM layouts
    WHERE number = OLD.layout AND NOT EXISTS (
        SELECT 1 FROM moments WHERE layout = OLD.layout
    );
END;
