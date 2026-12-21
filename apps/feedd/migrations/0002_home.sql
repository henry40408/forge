ALTER TABLE feeds ADD COLUMN frequency TEXT CHECK (frequency IN ('occasional', 'regular', 'frequent'));

ALTER TABLE feeds ADD COLUMN frequency_day INTEGER;

CREATE TABLE read_articles (
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    article_id INTEGER NOT NULL REFERENCES articles(id) ON DELETE CASCADE,
    PRIMARY KEY (user_id, article_id)
) STRICT, WITHOUT ROWID;

CREATE INDEX read_articles_by_article ON read_articles (article_id);

DROP INDEX articles_by_published;
