-- The Tuesday game runs from 20:00 to 21:45 (105 minutes).
-- Change only rows that still have the 120-minute default from migration 017,
-- so that a length an admin already chose stays as it is.
UPDATE slot_schedules
SET duration_minutes = 105
WHERE weekday = 2 AND time_local = '20:00' AND duration_minutes = 120;

-- Games of those schedules get the same length when they fall on a Tuesday
-- (occurrence_date is the Berlin date; %w gives 2 for Tuesday), unless an
-- admin edited the game.
UPDATE slots
SET duration_minutes = 105
WHERE duration_minutes = 120
  AND is_override = 0
  AND strftime('%w', occurrence_date) = '2'
  AND schedule_id IN (
      SELECT id FROM slot_schedules
      WHERE weekday = 2 AND time_local = '20:00' AND duration_minutes = 105
  );
