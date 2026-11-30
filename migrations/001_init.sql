CREATE TABLE IF NOT EXISTS schema_migrations (
    version INTEGER PRIMARY KEY,
    applied_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE IF NOT EXISTS lesson_progress (
    lesson_id TEXT PRIMARY KEY NOT NULL,
    course_id TEXT NOT NULL,
    module_id TEXT NOT NULL,
    completed INTEGER NOT NULL DEFAULT 0 CHECK (completed IN (0, 1)),
    position_seconds REAL NOT NULL DEFAULT 0.0,
    duration_seconds REAL NOT NULL DEFAULT 0.0,
    completed_at TEXT,
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_lesson_progress_course_id
    ON lesson_progress (course_id);

CREATE TABLE IF NOT EXISTS course_last_activity (
    course_id TEXT PRIMARY KEY NOT NULL,
    last_lesson_id TEXT NOT NULL,
    last_module_id TEXT NOT NULL,
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_course_last_activity_updated_at
    ON course_last_activity (updated_at DESC);

CREATE TABLE IF NOT EXISTS lesson_notes (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    lesson_id TEXT NOT NULL,
    course_id TEXT NOT NULL,
    timestamp_seconds REAL NOT NULL DEFAULT 0.0,
    content TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_lesson_notes_lesson_ts
    ON lesson_notes (lesson_id, timestamp_seconds ASC, id ASC);

CREATE INDEX IF NOT EXISTS idx_lesson_notes_course_id
    ON lesson_notes (course_id);
