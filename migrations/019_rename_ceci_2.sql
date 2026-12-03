-- The Monday location is called "Ceci 2". Fix spellings such as "CECI2" or "Ceci2".
-- Activity log rows keep the venue name from the time of the action.
UPDATE slot_schedules
SET venue = 'Ceci 2'
WHERE upper(replace(venue, ' ', '')) = 'CECI2' AND venue != 'Ceci 2';

UPDATE slots
SET venue = 'Ceci 2'
WHERE upper(replace(venue, ' ', '')) = 'CECI2' AND venue != 'Ceci 2';
