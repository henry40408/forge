ALTER TABLE feeds DROP COLUMN updated_at;

ALTER TABLE feeds ADD COLUMN checked_at INTEGER;
