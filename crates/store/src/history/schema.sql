-- The history (D-171): stretches of time, each with everything that was
-- recorded in it, and what the numbers in them stand for.

CREATE TABLE series (
    number INTEGER PRIMARY KEY,
    host_id TEXT NOT NULL,
    entity_id TEXT NOT NULL,
    metric_id TEXT NOT NULL,
    scope TEXT NOT NULL
) STRICT;

-- The GPU processes.
CREATE TABLE runs (
    number INTEGER PRIMARY KEY,
    host_id TEXT NOT NULL,
    boot_id TEXT NOT NULL,
    pid_namespace TEXT NOT NULL,
    pid INTEGER NOT NULL,
    start_time_ticks INTEGER NOT NULL,
    name TEXT NOT NULL,
    command TEXT NOT NULL,
    cwd TEXT NOT NULL,
    uid INTEGER,
    -- GPU labels, one per line.
    gpus TEXT NOT NULL,
    started_utc_ns INTEGER NOT NULL,
    last_seen_utc_ns INTEGER NOT NULL,
    ended_utc_ns INTEGER,
    -- NULL while it runs; else the cause and its signal or exit code.
    end_cause TEXT,
    end_code INTEGER,
    -- What the probe read once.
    parent_pid INTEGER,
    parent_name TEXT NOT NULL,
    executable TEXT NOT NULL,
    cgroup TEXT NOT NULL,
    nice INTEGER,
    -- Of each metric in RunMetric's order the seconds held, the mean and the
    -- peak, as little-endian doubles, through the last one that has any.
    figures BLOB NOT NULL,
    UNIQUE (host_id, boot_id, pid_namespace, pid, start_time_ticks)
) STRICT;

CREATE TABLE blocks (
    -- BlockId::code: when it begins, and its level.
    code INTEGER PRIMARY KEY,
    -- 1 while its time goes on.
    is_open INTEGER NOT NULL,
    -- By dgxtop-compression.
    packed BLOB NOT NULL
) STRICT;

-- The highest number a series or a run ever had: the blocks may still hold
-- some that are gone.
CREATE TABLE last_number (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    number INTEGER NOT NULL
) STRICT;
