ALTER TABLE feeds ADD COLUMN new_level TEXT NOT NULL DEFAULT 'auto' CHECK (new_level IN ('auto', 'now', 'normal', 'less', 'saved'));

UPDATE feeds SET new_level = CASE level WHEN 'weekly' THEN 'less' ELSE level END WHERE level_is_manual = 1;

ALTER TABLE feeds DROP COLUMN level_is_manual;

ALTER TABLE feeds DROP COLUMN level;

ALTER TABLE feeds DROP COLUMN level_week;

ALTER TABLE feeds RENAME COLUMN new_level TO level;
