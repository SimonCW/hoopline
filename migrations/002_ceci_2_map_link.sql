-- Map link for the Monday location "Ceci 2".
-- Change only rows without a link, so a link an admin set stays as it is.
-- The revision changes too, so an edit form that was open before this
-- migration fails with a conflict instead of clearing the link again.
UPDATE slot_schedules
SET map_url = 'https://maps.app.goo.gl/zeZXyWr8bHDot9Qg6', revision = revision + 1
WHERE venue = 'Ceci 2' AND map_url = '';

UPDATE slots
SET map_url = 'https://maps.app.goo.gl/zeZXyWr8bHDot9Qg6', revision = revision + 1
WHERE venue = 'Ceci 2' AND map_url = '';
