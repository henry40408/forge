CREATE TABLE devices (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    token TEXT NOT NULL UNIQUE,
    origin TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    UNIQUE (user_id, name)
) STRICT;

CREATE TABLE upstreams (
    id INTEGER PRIMARY KEY,
    position INTEGER NOT NULL,
    address TEXT NOT NULL UNIQUE
) STRICT;

INSERT INTO upstreams (position, address) VALUES
    (1, 'https://1.1.1.1/dns-query'),
    (2, 'https://9.9.9.9/dns-query');

CREATE TABLE lists (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    url TEXT NOT NULL UNIQUE,
    etag TEXT,
    fetched_at INTEGER NOT NULL,
    attempted_at INTEGER NOT NULL,
    failed INTEGER NOT NULL DEFAULT 0 CHECK (failed IN (0, 1)),
    rules INTEGER NOT NULL,
    skipped INTEGER NOT NULL
) STRICT;

CREATE TABLE list_bodies (
    list_id INTEGER PRIMARY KEY REFERENCES lists(id) ON DELETE CASCADE,
    body BLOB NOT NULL
) STRICT;

CREATE TABLE domain_rules (
    domain TEXT PRIMARY KEY,
    action TEXT NOT NULL CHECK (action IN ('allow', 'block'))
) STRICT, WITHOUT ROWID;

CREATE TABLE log_names (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE
) STRICT;

CREATE TABLE log_reasons (
    id INTEGER PRIMARY KEY,
    kind INTEGER NOT NULL,
    text TEXT NOT NULL,
    UNIQUE (kind, text)
) STRICT;

CREATE TABLE logs (
    id INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    device_id INTEGER NOT NULL DEFAULT 0,
    ip TEXT,
    name_id INTEGER NOT NULL,
    result INTEGER NOT NULL,
    reason_id INTEGER
) STRICT;

CREATE INDEX logs_by_device_result ON logs (device_id, result, id, name_id);
