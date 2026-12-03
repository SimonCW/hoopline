-- Complete schema for a new database.
-- The earlier migrations 001-019 were squashed into this file on 2026-12-03.
-- A database created by those migrations cannot be used with this version.
-- Column order matches the old schema, because some queries insert by position.

CREATE TABLE users (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    is_admin INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);

-- Recurring games. The time refers to Europe/Berlin.
CREATE TABLE slot_schedules (
    id INTEGER PRIMARY KEY,
    weekday INTEGER NOT NULL, -- 1=Mon ... 7=Sun
    time_local TEXT NOT NULL, -- HH:MM
    venue TEXT NOT NULL,
    max_players INTEGER NOT NULL DEFAULT 15,
    max_waitlist INTEGER NOT NULL DEFAULT 5,
    is_active INTEGER NOT NULL DEFAULT 1,
    revision INTEGER NOT NULL DEFAULT 0 CHECK (revision >= 0),
    map_url TEXT NOT NULL DEFAULT '',
    duration_minutes INTEGER NOT NULL DEFAULT 120
        CHECK (duration_minutes BETWEEN 15 AND 600),
    UNIQUE (weekday, time_local, venue)
);

-- Games. A generated game has a schedule and the Berlin date of its occurrence.
CREATE TABLE slots (
    id INTEGER PRIMARY KEY,
    datetime TEXT NOT NULL,
    venue TEXT NOT NULL,
    max_players INTEGER NOT NULL DEFAULT 15,
    max_waitlist INTEGER NOT NULL DEFAULT 5,
    revision INTEGER NOT NULL DEFAULT 0 CHECK (revision >= 0),
    schedule_id INTEGER REFERENCES slot_schedules(id),
    occurrence_date TEXT,
    is_override INTEGER NOT NULL DEFAULT 0 CHECK (is_override IN (0, 1)),
    map_url TEXT NOT NULL DEFAULT '',
    theme_progress_processed INTEGER NOT NULL DEFAULT 0,
    duration_minutes INTEGER NOT NULL DEFAULT 120
        CHECK (duration_minutes BETWEEN 15 AND 600)
);

CREATE UNIQUE INDEX slots_datetime_venue_unique ON slots(datetime, venue);
CREATE UNIQUE INDEX slots_schedule_occurrence_unique ON slots(schedule_id, occurrence_date);
CREATE INDEX slots_pending_theme_progress ON slots(julianday(datetime))
    WHERE theme_progress_processed = 0;

-- AUTOINCREMENT keeps booking IDs unique for the activity log, also after deletes.
CREATE TABLE bookings (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    slot_id INTEGER NOT NULL REFERENCES slots(id),
    user_id INTEGER NOT NULL REFERENCES users(id),
    position INTEGER NOT NULL,
    is_waitlist INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE(slot_id, user_id)
);

CREATE TABLE slot_generation_exclusions (
    venue TEXT NOT NULL,
    local_date TEXT NOT NULL,
    PRIMARY KEY (venue, local_date)
);

CREATE TABLE schedule_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    sunday_release_time TEXT NOT NULL,
    revision INTEGER NOT NULL DEFAULT 0 CHECK (revision >= 0)
);

CREATE TABLE admin_sessions (
    token TEXT PRIMARY KEY,
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    expires_at INTEGER NOT NULL
);

CREATE TABLE admin_login_failures (
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    attempted_at INTEGER NOT NULL
);

CREATE TABLE preview_seed (
    id INTEGER PRIMARY KEY CHECK (id = 1)
);

-- Keep history when a member or game is deleted. Snapshots remain unchanged.
CREATE TABLE activity_log (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    occurred_at TEXT NOT NULL,
    occurred_local_date TEXT NOT NULL,
    kind TEXT NOT NULL,
    actor_user_id INTEGER REFERENCES users(id) ON DELETE SET NULL,
    actor_name TEXT NOT NULL,
    subject_user_id INTEGER REFERENCES users(id) ON DELETE SET NULL,
    subject_name TEXT NOT NULL,
    slot_id INTEGER REFERENCES slots(id) ON DELETE SET NULL,
    slot_starts_at TEXT,
    slot_local_date TEXT,
    venue TEXT,
    schema_version INTEGER NOT NULL DEFAULT 1,
    details TEXT NOT NULL CHECK (json_valid(details) AND json_type(details) = 'object')
);

CREATE INDEX activity_log_subject_time ON activity_log(subject_user_id, occurred_at, id);
CREATE INDEX activity_log_slot_time ON activity_log(slot_id, occurred_at, id);
CREATE INDEX activity_log_kind_time ON activity_log(kind, occurred_at, id);

-- A device token proves ownership of one browser installation, not a member.
-- identity_revision rejects enrollment requests sent before the device changed member.
-- locale is NULL until the next enrollment or language switch.
CREATE TABLE push_devices (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    token_hash BLOB NOT NULL UNIQUE,
    user_id INTEGER REFERENCES users(id) ON DELETE SET NULL,
    endpoint TEXT UNIQUE,
    p256dh TEXT,
    auth TEXT,
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    generation INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    identity_revision INTEGER NOT NULL DEFAULT 0,
    locale TEXT CHECK (locale IN ('en', 'de')),
    CHECK ((endpoint IS NULL AND p256dh IS NULL AND auth IS NULL)
        OR (endpoint IS NOT NULL AND p256dh IS NOT NULL AND auth IS NOT NULL))
);

CREATE INDEX push_devices_user ON push_devices(user_id);

CREATE TABLE push_jobs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    kind TEXT NOT NULL CHECK (kind IN ('waitlist_promoted', 'test')),
    device_id INTEGER NOT NULL REFERENCES push_devices(id) ON DELETE CASCADE,
    generation INTEGER NOT NULL,
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    booking_id INTEGER REFERENCES bookings(id) ON DELETE CASCADE,
    created_at INTEGER NOT NULL,
    next_attempt_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    completed_at INTEGER,
    attempts INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'claimed', 'accepted', 'skipped', 'failed')),
    error_category TEXT,
    claim_token TEXT,
    lease_until INTEGER,
    CHECK ((kind = 'waitlist_promoted' AND booking_id IS NOT NULL)
        OR (kind = 'test' AND booking_id IS NULL))
);

CREATE UNIQUE INDEX push_jobs_promotion ON push_jobs(booking_id, device_id, kind)
    WHERE kind = 'waitlist_promoted';
CREATE INDEX push_jobs_due ON push_jobs(status, next_attempt_at);

CREATE TABLE theme_progress (
    user_id INTEGER PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    qualifying_games INTEGER NOT NULL CHECK (qualifying_games > 0)
);

CREATE TABLE theme_unlocks (
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    theme TEXT NOT NULL,
    activity_id INTEGER NOT NULL REFERENCES activity_log(id),
    PRIMARY KEY (user_id, theme)
);

-- Seed data. A new database has no members, games or bookings.
INSERT INTO slot_schedules
    (id, weekday, time_local, venue, max_players, max_waitlist, is_active, map_url, duration_minutes)
VALUES
    (1, 1, '20:00', 'Ceci 2', 15, 5, 1, '', 120),
    (2, 2, '20:00', 'Ceci', 15, 5, 1,
        'https://www.google.com/maps/search/?api=1&query=Ceciliengymnasium+Halle+1%2C+Niederm%C3%BChlenkamp+5%2C+33604+Bielefeld',
        105),
    (3, 4, '20:00', 'Diesterweg', 15, 5, 1,
        'https://www.google.com/maps/search/?api=1&query=Diesterwegschule%2C+Rohrteichstra%C3%9Fe+73%2C+33602+Bielefeld',
        120);

INSERT INTO schedule_settings (id, sunday_release_time) VALUES (1, '19:00');
