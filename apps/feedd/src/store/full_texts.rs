use super::{articles, filters, texts};
use crate::excerpt::searchable_text;
use rusqlite::{Connection, OptionalExtension, params};

const FIND_SQL: &str = "SELECT t.content, t.fetched_at FROM full_texts t JOIN articles a ON a.id = t.article_id JOIN feeds f ON f.id = a.feed_id WHERE f.user_id = ?1 AND t.article_id = ?2";

const SAVE_SQL: &str = "INSERT INTO full_texts (article_id, content, fetched_at) VALUES (?1, ?2, ?3) ON CONFLICT (article_id) DO UPDATE SET content = excluded.content, fetched_at = excluded.fetched_at";

const DELETE_SQL: &str = "DELETE FROM full_texts WHERE article_id = ?1";

pub struct FullText {
    pub content: String,
    pub fetched_at: i64,
}

pub struct NewFullText<'a> {
    pub user_id: i64,
    pub article_id: i64,
    pub content: &'a str,
    pub text: &'a str,
    pub fetched_at: i64,
}

pub fn find(
    conn: &Connection,
    user_id: i64,
    article_id: i64,
) -> rusqlite::Result<Option<FullText>> {
    conn.query_row(FIND_SQL, params![user_id, article_id], |row| {
        Ok(FullText {
            content: row.get(0)?,
            fetched_at: row.get(1)?,
        })
    })
    .optional()
}

pub fn save(conn: &mut Connection, new: &NewFullText) -> rusqlite::Result<bool> {
    let tx = conn.transaction()?;
    if articles::find_for_user(&tx, new.user_id, new.article_id)?.is_none() {
        return Ok(false);
    }
    tx.execute(
        SAVE_SQL,
        params![new.article_id, new.content, new.fetched_at],
    )?;
    texts::replace(&tx, new.article_id, new.text)?;
    filters::match_article(&tx, new.article_id)?;
    tx.commit()?;
    Ok(true)
}

pub fn delete(conn: &mut Connection, user_id: i64, article_id: i64) -> rusqlite::Result<bool> {
    let tx = conn.transaction()?;
    let Some(article) = articles::find_for_user(&tx, user_id, article_id)? else {
        return Ok(false);
    };
    tx.execute(DELETE_SQL, [article_id])?;
    texts::replace(&tx, article_id, &searchable_text(&article.content))?;
    filters::match_article(&tx, article_id)?;
    tx.commit()?;
    Ok(true)
}
