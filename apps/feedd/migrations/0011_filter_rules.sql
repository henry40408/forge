CREATE TABLE filter_rules (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    query TEXT NOT NULL,
    UNIQUE (user_id, query)
) STRICT;
CREATE TABLE filtered_articles (
    article_id INTEGER NOT NULL REFERENCES articles(id) ON DELETE CASCADE,
    rule_id INTEGER NOT NULL REFERENCES filter_rules(id) ON DELETE CASCADE,
    PRIMARY KEY (article_id, rule_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX filtered_articles_by_rule ON filtered_articles (rule_id);
