ALTER TABLE users ADD COLUMN is_admin INTEGER NOT NULL DEFAULT 0 CHECK (is_admin IN (0, 1));

ALTER TABLE users ADD COLUMN must_change_password INTEGER NOT NULL DEFAULT 0 CHECK (must_change_password IN (0, 1));

ALTER TABLE users ADD COLUMN temp_password_expires_at INTEGER CHECK (temp_password_expires_at IS NULL OR must_change_password = 1);

ALTER TABLE users ADD COLUMN disabled_at INTEGER CHECK (disabled_at IS NULL OR is_admin = 0);

UPDATE users SET is_admin = 1 WHERE id = (SELECT MIN(id) FROM users);
