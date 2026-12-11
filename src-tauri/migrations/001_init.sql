-- Chronos (calendar-x86) Initial SQLite Schema
-- WAL mode & foreign_keys are enabled per connection at runtime;
-- foreign_keys is also enforced here for schema execution safety.

PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS accounts (
    id TEXT PRIMARY KEY,
    provider TEXT NOT NULL CHECK(provider IN ('google', 'microsoft', 'local')),
    email TEXT NOT NULL,
    display_name TEXT NOT NULL,
    avatar_url TEXT,
    status TEXT NOT NULL DEFAULT 'connected',
    last_sync_at TEXT,
    last_error TEXT,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS calendars (
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    provider TEXT NOT NULL CHECK(provider IN ('google', 'microsoft', 'local')),
    remote_id TEXT,
    name TEXT NOT NULL,
    color TEXT NOT NULL DEFAULT '#0A84FF',
    is_visible INTEGER NOT NULL DEFAULT 1,
    is_primary INTEGER NOT NULL DEFAULT 0,
    is_read_only INTEGER NOT NULL DEFAULT 0,
    timezone TEXT,
    sync_token TEXT,
    etag TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE(account_id, remote_id)
);

CREATE TABLE IF NOT EXISTS events (
    id TEXT PRIMARY KEY,
    calendar_id TEXT NOT NULL REFERENCES calendars(id) ON DELETE CASCADE,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    remote_id TEXT,
    ical_uid TEXT,
    etag TEXT,
    title TEXT NOT NULL,
    description TEXT,
    location TEXT,
    start_utc TEXT NOT NULL,
    end_utc TEXT NOT NULL,
    original_timezone TEXT,
    is_all_day INTEGER NOT NULL DEFAULT 0,
    rrule TEXT,
    recurrence_id TEXT,
    exdates_json TEXT NOT NULL DEFAULT '[]',
    status TEXT NOT NULL DEFAULT 'confirmed',
    meeting_url TEXT,
    meeting_provider TEXT,
    attendees_json TEXT NOT NULL DEFAULT '[]',
    reminders_json TEXT NOT NULL DEFAULT '[]',
    color_override TEXT,
    sync_state TEXT NOT NULL DEFAULT 'synced',
    local_updated_at TEXT NOT NULL,
    remote_updated_at TEXT,
    created_at TEXT NOT NULL,
    deleted_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_events_calendar_range
    ON events(calendar_id, start_utc, end_utc);

CREATE INDEX IF NOT EXISTS idx_events_range
    ON events(start_utc, end_utc);

CREATE INDEX IF NOT EXISTS idx_events_remote
    ON events(account_id, remote_id);

CREATE INDEX IF NOT EXISTS idx_events_ical_uid
    ON events(calendar_id, ical_uid);

CREATE INDEX IF NOT EXISTS idx_events_sync_state
    ON events(sync_state);

CREATE INDEX IF NOT EXISTS idx_events_rrule
    ON events(rrule) WHERE rrule IS NOT NULL;

CREATE TABLE IF NOT EXISTS sync_outbox (
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    calendar_id TEXT NOT NULL,
    event_id TEXT NOT NULL,
    remote_id TEXT,
    operation TEXT NOT NULL CHECK(operation IN ('create', 'update', 'delete')),
    payload_json TEXT NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL DEFAULT 5,
    last_error TEXT,
    next_retry_at TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_sync_outbox_pending
    ON sync_outbox(account_id, next_retry_at, created_at);

CREATE TABLE IF NOT EXISTS app_settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS fired_reminders (
    event_id TEXT NOT NULL,
    occurrence_start_utc TEXT NOT NULL,
    minutes_before INTEGER NOT NULL,
    fired_at TEXT NOT NULL,
    PRIMARY KEY (event_id, occurrence_start_utc, minutes_before)
);

-- Instant local search via SQLite FTS5
CREATE VIRTUAL TABLE IF NOT EXISTS events_fts USING fts5(
    title,
    description,
    location,
    content='events',
    content_rowid='rowid',
    tokenize='unicode61 remove_diacritics 2'
);

CREATE TRIGGER IF NOT EXISTS events_ai AFTER INSERT ON events BEGIN
    INSERT INTO events_fts(rowid, title, description, location)
    VALUES (new.rowid, new.title, coalesce(new.description, ''), coalesce(new.location, ''));
END;

CREATE TRIGGER IF NOT EXISTS events_ad AFTER DELETE ON events BEGIN
    INSERT INTO events_fts(events_fts, rowid, title, description, location)
    VALUES ('delete', old.rowid, old.title, coalesce(old.description, ''), coalesce(old.location, ''));
END;

CREATE TRIGGER IF NOT EXISTS events_au AFTER UPDATE ON events BEGIN
    INSERT INTO events_fts(events_fts, rowid, title, description, location)
    VALUES ('delete', old.rowid, old.title, coalesce(old.description, ''), coalesce(old.location, ''));
    INSERT INTO events_fts(rowid, title, description, location)
    VALUES (new.rowid, new.title, coalesce(new.description, ''), coalesce(new.location, ''));
END;

-- Default local account & personal calendar seed
INSERT OR IGNORE INTO accounts (
    id, provider, email, display_name, status, created_at
) VALUES (
    'local-default', 'local', 'local@chronos', 'En mi PC', 'connected', '2026-01-01T00:00:00Z'
);

INSERT OR IGNORE INTO calendars (
    id, account_id, provider, remote_id, name, color, is_visible, is_primary, is_read_only, created_at, updated_at
) VALUES (
    'cal-local-personal', 'local-default', 'local', NULL, 'Personal', '#0A84FF', 1, 1, 0, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'
);

INSERT OR IGNORE INTO app_settings (
    key, value, updated_at
) VALUES (
    'date_format', 'DD/MM/YYYY', '2026-01-01T00:00:00Z'
);
