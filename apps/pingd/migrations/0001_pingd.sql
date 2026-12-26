CREATE TABLE settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    base_url TEXT,
    ntfy_url TEXT,
    ntfy_token TEXT,
    pushover_token TEXT
) STRICT;

INSERT INTO settings (id) VALUES (1);

CREATE TABLE projects (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    UNIQUE (user_id, name)
) STRICT;

CREATE TABLE channels (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    kind INTEGER NOT NULL CHECK (kind IN (1, 2)),
    target TEXT NOT NULL,
    lang INTEGER NOT NULL CHECK (lang IN (1, 2)),
    problem INTEGER,
    problem_at INTEGER,
    UNIQUE (project_id, name)
) STRICT;

CREATE TABLE checks (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    uuid BLOB NOT NULL UNIQUE CHECK (length(uuid) = 16),
    by_cron INTEGER NOT NULL CHECK (by_cron IN (0, 1)),
    every INTEGER NOT NULL,
    cron TEXT NOT NULL,
    zone TEXT NOT NULL,
    grace INTEGER NOT NULL,
    run_limit INTEGER NOT NULL,
    paused INTEGER NOT NULL DEFAULT 0 CHECK (paused IN (0, 1)),
    last_at INTEGER,
    ended_at INTEGER,
    failed INTEGER NOT NULL DEFAULT 0 CHECK (failed IN (0, 1)),
    started_at INTEGER,
    open_since INTEGER,
    due_at INTEGER,
    deadline_at INTEGER,
    alerted INTEGER NOT NULL DEFAULT 0 CHECK (alerted IN (0, 1)),
    UNIQUE (project_id, name)
) STRICT;

CREATE INDEX checks_by_deadline ON checks (deadline_at)
WHERE alerted = 0 AND paused = 0 AND deadline_at IS NOT NULL;

CREATE TABLE check_channels (
    check_id INTEGER NOT NULL REFERENCES checks(id) ON DELETE CASCADE,
    channel_id INTEGER NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
    sent_at INTEGER,
    PRIMARY KEY (check_id, channel_id)
) STRICT, WITHOUT ROWID;

CREATE INDEX check_channels_by_channel ON check_channels (channel_id);

CREATE TABLE reports (
    id INTEGER PRIMARY KEY,
    check_id INTEGER NOT NULL,
    at INTEGER NOT NULL,
    failed INTEGER NOT NULL CHECK (failed IN (0, 1)),
    took INTEGER,
    log_state INTEGER NOT NULL DEFAULT 0 CHECK (log_state IN (0, 1, 2)),
    log BLOB
) STRICT;

CREATE INDEX reports_by_check ON reports (check_id, id);

CREATE TABLE deleted_checks (id INTEGER PRIMARY KEY) STRICT;

CREATE TRIGGER checks_deleted AFTER DELETE ON checks
BEGIN
    INSERT INTO deleted_checks (id) VALUES (old.id);
END;

CREATE TABLE deliveries (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    channel_id INTEGER NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
    check_id INTEGER NOT NULL REFERENCES checks(id) ON DELETE CASCADE,
    event INTEGER NOT NULL CHECK (event IN (1, 2, 3, 4)),
    at INTEGER NOT NULL,
    refused INTEGER NOT NULL DEFAULT 0 CHECK (refused IN (0, 1))
) STRICT;

CREATE INDEX deliveries_by_channel ON deliveries (channel_id, id);

CREATE INDEX deliveries_by_check ON deliveries (check_id);
