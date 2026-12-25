-- The Overview History: each series' bars of every size, the latest 300 of
-- each.

-- A series in every boot: its metric key without the boot.
CREATE TABLE tier_series (
    series_id INTEGER PRIMARY KEY,
    host_id TEXT NOT NULL,
    entity_id TEXT NOT NULL,
    metric_id TEXT NOT NULL,
    scope TEXT NOT NULL,
    UNIQUE (host_id, entity_id, metric_id, scope)
) STRICT;

-- One bar of a size (Tier::code): 1 a minute, 2 ten minutes, 3 to 12 five
-- minutes, 30 minutes, 1, 2, 4, 6, 8, 12, 18 and 24 hours. It holds what
-- makes merging exact: the time held, the time-weighted sum, the extremes.
-- `sample_count` and `total` have no reader any more; dropping them would
-- make every file start over.
CREATE TABLE tier_buckets (
    series_id INTEGER NOT NULL REFERENCES tier_series (series_id) ON DELETE CASCADE,
    tier INTEGER NOT NULL CHECK (tier BETWEEN 1 AND 12),
    start_utc_ns INTEGER NOT NULL,
    covered_ns INTEGER NOT NULL CHECK (covered_ns > 0),
    weighted_sum REAL NOT NULL,
    minimum REAL,
    maximum REAL,
    sample_count INTEGER NOT NULL CHECK (sample_count >= 0),
    total TEXT CHECK (total IS NULL OR length(total) BETWEEN 1 AND 20),
    PRIMARY KEY (series_id, tier, start_utc_ns)
) STRICT, WITHOUT ROWID;
