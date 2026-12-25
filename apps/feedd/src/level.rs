use rusqlite::types::{Assign, FromSql, FromSqlError, FromSqlResult, ToSql, ValueRef};
use ui::Text;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Auto,
    Now,
    Normal,
    Less,
    Saved,
}

impl Level {
    pub const ALL: [Level; 5] = [
        Level::Auto,
        Level::Now,
        Level::Normal,
        Level::Less,
        Level::Saved,
    ];

    pub fn parse(value: &str) -> Option<Level> {
        Level::ALL.into_iter().find(|level| level.as_str() == value)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Level::Auto => "auto",
            Level::Now => "now",
            Level::Normal => "normal",
            Level::Less => "less",
            Level::Saved => "saved",
        }
    }

    pub fn label(self) -> Text {
        match self {
            Level::Auto => Text {
                en: "Auto",
                zh: "自動",
            },
            Level::Now => Text {
                en: "Always",
                zh: "立即",
            },
            Level::Normal => Text {
                en: "Normal",
                zh: "正常",
            },
            Level::Less => Text {
                en: "Less",
                zh: "較少",
            },
            Level::Saved => Text {
                en: "Archive",
                zh: "只收藏",
            },
        }
    }
}

impl FromSql for Level {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let stored = value.as_str()?;
        Level::parse(stored).ok_or_else(|| FromSqlError::Other(format!("level {stored}").into()))
    }
}

impl ToSql for Level {
    fn to_sql(&self, target: Assign) -> rusqlite::Result<()> {
        self.as_str().to_sql(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn stored_level(sql: &str) -> rusqlite::Result<Level> {
        let conn = Connection::open_in_memory().unwrap();
        conn.query_row(sql, [], |row| row.get(0))
    }

    #[test]
    fn stored_levels_are_parsed_and_unknown_ones_are_not() {
        assert_eq!(Level::parse("auto"), Some(Level::Auto));
        assert_eq!(Level::parse("now"), Some(Level::Now));
        assert_eq!(Level::parse("normal"), Some(Level::Normal));
        assert_eq!(Level::parse("less"), Some(Level::Less));
        assert_eq!(Level::parse("saved"), Some(Level::Saved));
        for unknown in [
            "", "Auto", "daily", "weekly", " now", "now ", "自動", "manual",
        ] {
            assert_eq!(Level::parse(unknown), None, "{unknown:?}");
        }
    }

    #[test]
    fn levels_round_trip_through_their_stored_text() {
        for level in Level::ALL {
            assert_eq!(Level::parse(level.as_str()), Some(level));
            let conn = Connection::open_in_memory().unwrap();
            let stored: Level = conn
                .query_row("SELECT ?1", [level], |row| row.get(0))
                .unwrap();
            assert_eq!(stored, level);
        }
    }

    #[test]
    fn levels_read_from_a_row_and_unknown_values_fail() {
        assert_eq!(stored_level("SELECT 'less'").unwrap(), Level::Less);
        assert!(stored_level("SELECT 'daily'").is_err());
        assert!(stored_level("SELECT 3").is_err());
    }

    #[test]
    fn levels_come_in_page_order_with_their_labels() {
        let shown: Vec<(&str, &str)> = Level::ALL
            .iter()
            .map(|level| (level.as_str(), level.label().zh))
            .collect();
        assert_eq!(
            shown,
            [
                ("auto", "自動"),
                ("now", "立即"),
                ("normal", "正常"),
                ("less", "較少"),
                ("saved", "只收藏"),
            ]
        );
    }
}
