-- Per-device permission to read this device's clipboard history (v0.7.0).
-- A row means the user granted that trusted device access. Off by default;
-- revoking trust deletes the row. The clipboard_share_all setting lives in
-- the key-value settings table and defaults to off when absent.
CREATE TABLE IF NOT EXISTS clipboard_grants (
    device_id  TEXT    PRIMARY KEY,
    granted_at INTEGER NOT NULL
);
