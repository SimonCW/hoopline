-- Games have an end time. Existing schedules and games get the usual two hours.
ALTER TABLE slot_schedules ADD COLUMN duration_minutes INTEGER NOT NULL DEFAULT 120
    CHECK (duration_minutes BETWEEN 15 AND 600);
ALTER TABLE slots ADD COLUMN duration_minutes INTEGER NOT NULL DEFAULT 120
    CHECK (duration_minutes BETWEEN 15 AND 600);
