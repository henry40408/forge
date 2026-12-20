CREATE TABLE sessions_v2 (
    token TEXT PRIMARY KEY,
    public_id TEXT NOT NULL UNIQUE,
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at INTEGER NOT NULL,
    last_seen_at INTEGER NOT NULL,
    device TEXT NOT NULL DEFAULT ''
) STRICT;

INSERT INTO sessions_v2 (token, public_id, user_id, created_at, last_seen_at)
SELECT token, lower(hex(randomblob(16))), user_id, created_at, last_seen_at FROM sessions;

DROP TABLE sessions;

ALTER TABLE sessions_v2 RENAME TO sessions;

CREATE INDEX sessions_by_user ON sessions (user_id);
