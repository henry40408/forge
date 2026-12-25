pub mod articles;
pub mod candidates;
pub mod favicons;
pub mod feeds;
pub mod filters;
#[cfg(test)]
mod filters_tests;
pub mod full_texts;
#[cfg(test)]
mod full_texts_tests;
pub mod home;
pub mod levels;
pub mod read_marks;
#[cfg(test)]
mod read_state_tests;
pub mod search;
#[cfg(test)]
mod search_tests;
pub mod sites;
pub mod subscriptions;
pub mod texts;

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

    pub fn add_feed(conn: &Connection, user_id: i64, url: &str) -> i64 {
        let fields = FeedFields {
            url,
            title: "Feed",
            site_url: "https://example.com/",
            icon_url: None,
            etag: None,
            last_modified: None,
            title_from_opml: false,
        };
        feeds::insert_for_user(conn, user_id, &fields)
            .unwrap()
            .unwrap()
    }
}
