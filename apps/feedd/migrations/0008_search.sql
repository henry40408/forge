ALTER TABLE read_articles ADD COLUMN opened_at INTEGER;
UPDATE read_articles SET opened_at = read_at;
ALTER TABLE read_articles DROP COLUMN read_at;
CREATE TABLE article_texts (
    article_id INTEGER PRIMARY KEY REFERENCES articles(id) ON DELETE CASCADE,
    text TEXT NOT NULL
) STRICT;
