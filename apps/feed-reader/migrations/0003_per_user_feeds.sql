CREATE TEMP TABLE kept_sequence AS SELECT name, seq FROM sqlite_sequence WHERE name IN ('feeds', 'articles');

DROP TABLE read_articles;
DROP TABLE favicons;
DROP TABLE articles;
DROP TABLE subscriptions;
DROP TABLE feeds;

CREATE TABLE feeds (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    url TEXT NOT NULL,
    title TEXT NOT NULL,
    site_url TEXT NOT NULL,
    icon_url TEXT,
    etag TEXT,
    last_modified TEXT,
    fetch_status TEXT NOT NULL DEFAULT 'pending' CHECK (fetch_status IN ('pending', 'ok', 'failed')),
    fetch_error TEXT,
    updated_at INTEGER,
    favicon_checked_at INTEGER,
    frequency TEXT CHECK (frequency IN ('occasional', 'regular', 'frequent')),
    frequency_day INTEGER,
    title_from_opml INTEGER NOT NULL DEFAULT 0 CHECK (title_from_opml IN (0, 1)),
    UNIQUE (user_id, url)
) STRICT;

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

CREATE TABLE favicons (
    feed_id INTEGER PRIMARY KEY REFERENCES feeds(id) ON DELETE CASCADE,
    content_type TEXT NOT NULL CHECK (content_type IN ('image/png', 'image/x-icon', 'image/gif', 'image/jpeg', 'image/webp', 'image/svg+xml')),
    body BLOB NOT NULL CHECK (length(body) <= 102400),
    version INTEGER NOT NULL
) STRICT;

CREATE TABLE read_articles (
    article_id INTEGER PRIMARY KEY REFERENCES articles(id) ON DELETE CASCADE
) STRICT;

INSERT INTO sqlite_sequence (name, seq) SELECT name, seq FROM temp.kept_sequence;

DROP TABLE temp.kept_sequence;
