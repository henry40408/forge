CREATE TABLE read_articles_v8 (
    article_id INTEGER PRIMARY KEY REFERENCES articles(id) ON DELETE CASCADE,
    read_at INTEGER NOT NULL
) STRICT;

INSERT INTO read_articles_v8 (article_id, read_at) SELECT article_id, 0 FROM read_articles;

DROP TABLE read_articles;

ALTER TABLE read_articles_v8 RENAME TO read_articles;
