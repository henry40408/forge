mod time;

use std::fmt::Arguments;
use std::io::Write;
use std::time::{SystemTime, UNIX_EPOCH};

pub use time::{utc_clock, utc_date, utc_timestamp};

fn log_line(unix: i64, message: &str) -> String {
    format!("{} {}", utc_timestamp(unix), escape_line(message))
}

fn escape_line(message: &str) -> String {
    message.chars().map(escape_char).collect()
}

fn escape_char(character: char) -> String {
    if matches!(character, '"' | '\'' | '\\') {
        return character.to_string();
    }
    character.escape_debug().to_string()
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}

pub fn write(message: Arguments) {
    let line = log_line(unix_now(), &message.to_string());
    let _ = writeln!(std::io::stderr().lock(), "{line}");
}

#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => {
        $crate::write(format_args!($($arg)*))
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    const EPOCH: &str = "1970-01-01T00:00:00Z";

    fn escaped_message(message: &str) -> String {
        let line = log_line(0, message);
        line.strip_prefix(&format!("{EPOCH} "))
            .unwrap_or_else(|| panic!("line has no timestamp: {line:?}"))
            .to_owned()
    }

    #[test]
    fn log_line_starts_with_the_utc_timestamp() {
        assert_eq!(
            log_line(0, "listening on 127.0.0.1:3000"),
            "1970-01-01T00:00:00Z listening on 127.0.0.1:3000"
        );
        assert_eq!(
            log_line(1_700_000_000, "ready"),
            "2023-11-14T22:13:20Z ready"
        );
    }

    #[test]
    fn log_line_writes_line_breaks_as_escapes() {
        let line = log_line(0, "a\nb\r\nc\u{85}d\u{2028}e");
        for separator in ['\n', '\r', '\u{85}', '\u{2028}'] {
            assert!(!line.contains(separator), "U+{:04X}", separator as u32);
        }
        assert_eq!(line, r"1970-01-01T00:00:00Z a\nb\r\nc\u{85}d\u{2028}e");
    }

    #[test]
    fn log_line_escapes_every_control_and_format_character() {
        let hostile = (0x00..=0x1f)
            .chain(0x7f..=0x9f)
            .chain([
                0x200b, 0x200e, 0x200f, 0x2028, 0x2029, 0x202a, 0x202b, 0x202c, 0x202d, 0x202e,
                0x2060, 0x2066, 0x2067, 0x2068, 0x2069, 0x061c, 0xfeff, 0x00ad, 0xe0001,
            ])
            .map(|code| char::from_u32(code).unwrap());
        for character in hostile {
            let message = escaped_message(&character.to_string());
            assert!(!message.contains(character), "U+{:04X}", character as u32);
            assert!(message.starts_with('\\'), "U+{:04X}", character as u32);
        }
    }

    #[test]
    fn log_line_removes_the_escape_byte_from_terminal_sequences() {
        let line = log_line(0, "\u{1b}[31mred");
        assert!(!line.contains('\u{1b}'));
        assert_eq!(line, r"1970-01-01T00:00:00Z \u{1b}[31mred");
    }

    #[test]
    fn log_line_keeps_printable_text_readable() {
        assert_eq!(
            escaped_message("王小明 cannot fetch"),
            "王小明 cannot fetch"
        );
        assert_eq!(escaped_message(r#"a "b" \n 'c'"#), r#"a "b" \n 'c'"#);
    }

    #[test]
    fn log_line_does_not_escape_a_debug_quoted_value_again() {
        let message = format!("user={:?}", "a\"b\n\u{202e}\u{1b}[31m");
        assert_eq!(escaped_message(&message), message);
    }
}
