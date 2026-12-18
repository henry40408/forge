CREATE TABLE feeds (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    url TEXT NOT NULL UNIQUE,
    title TEXT NOT NULL,
    site_url TEXT NOT NULL,
    icon_url TEXT,
    etag TEXT,
    last_modified TEXT,
    fetch_status TEXT NOT NULL DEFAULT 'pending' CHECK (fetch_status IN ('pending', 'ok', 'failed')),
    fetch_error TEXT,
    updated_at INTEGER,
    favicon_checked_at INTEGER
) STRICT;

CREATE TABLE subscriptions (
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    feed_id INTEGER NOT NULL REFERENCES feeds(id) ON DELETE CASCADE,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, feed_id)
) STRICT, WITHOUT ROWID;

CREATE INDEX subscriptions_by_feed ON subscriptions (feed_id);

CREATE TABLE articles (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    feed_id INTEGER NOT NULL REFERENCES feeds(id) ON DELETE CASCADE,
    dedup_key TEXT NOT NULL,
    title TEXT NOT NULL,
    url TEXT,
    published_at INTEGER NOT NULL,
    content TEXT NOT NULL,
    UNIQUE (feed_id, dedup_key)
) STRICT;

CREATE INDEX articles_by_feed_published ON articles (feed_id, published_at DESC, id DESC);

CREATE INDEX articles_by_published ON articles (published_at DESC, id DESC);

CREATE TABLE favicons (
    feed_id INTEGER PRIMARY KEY REFERENCES feeds(id) ON DELETE CASCADE,
    content_type TEXT NOT NULL CHECK (content_type IN ('image/png', 'image/x-icon', 'image/gif', 'image/jpeg', 'image/webp', 'image/svg+xml')),
    body BLOB NOT NULL CHECK (length(body) <= 102400),
    version INTEGER NOT NULL
) STRICT;
