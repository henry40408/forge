ALTER TABLE feeds DROP COLUMN frequency;

ALTER TABLE feeds DROP COLUMN frequency_day;

ALTER TABLE feeds ADD COLUMN level TEXT NOT NULL DEFAULT 'now' CHECK (level IN ('now', 'weekly', 'saved'));

ALTER TABLE feeds ADD COLUMN level_is_manual INTEGER NOT NULL DEFAULT 0 CHECK (level_is_manual IN (0, 1) AND (level_is_manual = 1 OR level <> 'saved'));

ALTER TABLE feeds ADD COLUMN level_week INTEGER;

ALTER TABLE feeds ADD COLUMN counting_since INTEGER;

UPDATE feeds SET level_week = unixepoch('now', 'localtime', '-6 days', 'weekday 1', 'start of day', 'utc');

UPDATE feeds SET counting_since = unixepoch();

CREATE TEMP TABLE kept_sequence AS SELECT seq FROM sqlite_sequence WHERE name = 'articles';

CREATE TABLE articles_v5 (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    feed_id INTEGER NOT NULL REFERENCES feeds(id) ON DELETE CASCADE,
    dedup_key TEXT NOT NULL,
    title TEXT NOT NULL,
    url TEXT,
    published_at INTEGER NOT NULL,
    fetched_at INTEGER NOT NULL,
    content TEXT NOT NULL,
    UNIQUE (feed_id, dedup_key)
) STRICT;

INSERT INTO articles_v5 (id, feed_id, dedup_key, title, url, published_at, fetched_at, content) SELECT id, feed_id, dedup_key, title, url, published_at, published_at, content FROM articles;

CREATE TABLE read_articles_v5 (
    article_id INTEGER PRIMARY KEY REFERENCES articles_v5(id) ON DELETE CASCADE
) STRICT;

INSERT INTO read_articles_v5 (article_id) SELECT article_id FROM read_articles;

DROP TABLE read_articles;

DROP TABLE articles;

ALTER TABLE articles_v5 RENAME TO articles;

ALTER TABLE read_articles_v5 RENAME TO read_articles;

CREATE INDEX articles_by_feed_published ON articles (feed_id, published_at DESC, id DESC);

UPDATE sqlite_sequence SET seq = max(seq, (SELECT seq FROM temp.kept_sequence)) WHERE name = 'articles';

DROP TABLE temp.kept_sequence;
