-- Usage history for optional blended ranking (v0.7.0). One row per opened file
-- or launched app, written once per user action, never during search or scans.
CREATE TABLE IF NOT EXISTS usage_stats (
    kind        TEXT    NOT NULL CHECK (kind IN ('file', 'app')),
    key         TEXT    NOT NULL,
    open_count  INTEGER NOT NULL DEFAULT 0,
    last_opened INTEGER NOT NULL,
    PRIMARY KEY (kind, key)
) WITHOUT ROWID;
