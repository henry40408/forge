pub mod articles;
pub mod favicons;
pub mod feeds;
pub mod read_marks;
pub mod sites;
pub mod subscriptions;

#[cfg(test)]
pub mod test_support {
    use super::feeds::{self, FeedFields};
    use rusqlite::Connection;

    pub fn open() -> Connection {
        db_migrate::open_in_memory(crate::MIGRATIONS).unwrap()
    }

    pub fn add_user(conn: &Connection, username: &str) -> i64 {
        conn.execute("INSERT INTO users (username) VALUES (?1)", [username])
            .unwrap();
        conn.last_insert_rowid()
    }

    pub fn add_feed(conn: &Connection, url: &str) -> i64 {
        let fields = FeedFields {
            url,
            title: "Feed",
            site_url: "https://example.com/",
            icon_url: None,
            etag: None,
            last_modified: None,
        };
        feeds::find_or_insert(conn, &fields).unwrap()
    }
}
