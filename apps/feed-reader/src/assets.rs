pub(crate) const STYLE: &str = include_str!("../static/style.css");
pub(crate) const LOCAL_TIME: &str = include_str!("../static/local-time.js");
const STYLE_VERSION: u64 = content_version(STYLE.as_bytes());
const LOCAL_TIME_VERSION: u64 = content_version(LOCAL_TIME.as_bytes());

pub(crate) fn style_query() -> String {
    format!("v={STYLE_VERSION:016x}")
}

pub(crate) fn local_time_query() -> String {
    format!("v={LOCAL_TIME_VERSION:016x}")
}

pub(crate) fn style_href() -> String {
    format!("/style.css?{}", style_query())
}

pub(crate) fn local_time_href() -> String {
    format!("/local-time.js?{}", local_time_query())
}

const fn content_version(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut index = 0;
    while index < bytes.len() {
        hash ^= bytes[index] as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
        index += 1;
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file_version(name: &str) -> String {
        let path = format!("{}/static/{name}", env!("CARGO_MANIFEST_DIR"));
        format!("{:016x}", content_version(&std::fs::read(path).unwrap()))
    }

    #[test]
    fn content_version_is_fnv_1a() {
        assert_eq!(content_version(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(content_version(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(content_version(b"foobar"), 0x8594_4171_f739_67e8);
    }

    #[test]
    fn any_content_change_changes_the_version() {
        assert_ne!(content_version(b"a{}"), content_version(b"a{ }"));
    }

    #[test]
    fn hrefs_carry_the_version_of_the_files_on_disk() {
        assert_eq!(
            style_href(),
            format!("/style.css?v={}", file_version("style.css"))
        );
        assert_eq!(
            local_time_href(),
            format!("/local-time.js?v={}", file_version("local-time.js"))
        );
    }
}
