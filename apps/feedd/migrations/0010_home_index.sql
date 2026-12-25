DROP INDEX articles_by_feed_published;
CREATE INDEX articles_by_feed_published ON articles (feed_id, published_at DESC, id DESC, fetched_at);
