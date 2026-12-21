use encoding_rs::{Encoding, UTF_8};

pub fn to_utf8(bytes: &[u8]) -> String {
    let encoding = match Encoding::for_bom(bytes) {
        Some((encoding, _)) => encoding,
        None => declared_encoding(bytes).unwrap_or(UTF_8),
    };
    encoding.decode(bytes).0.into_owned()
}

fn declared_encoding(bytes: &[u8]) -> Option<&'static Encoding> {
    let rest = bytes.strip_prefix(b"<?xml")?;
    let end = rest.windows(2).position(|window| window == b"?>")?;
    let label = attribute_value(&rest[..end], b"encoding")?;
    Encoding::for_label(label)
}

fn attribute_value<'a>(declaration: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    let position = declaration
        .windows(name.len())
        .position(|window| window == name)?;
    let after_name = declaration[position + name.len()..].trim_ascii_start();
    let value = after_name.strip_prefix(b"=")?.trim_ascii_start();
    let [quote, body @ ..] = value else {
        return None;
    };
    if !matches!(quote, b'"' | b'\'') {
        return None;
    }
    let end = body.iter().position(|byte| byte == quote)?;
    Some(&body[..end])
}

#[cfg(test)]
mod tests {
    use super::to_utf8;

    const BIG5_FIXTURE: &[u8] = include_bytes!("../../tests/fixtures/big5.xml");

    #[test]
    fn decodes_utf8_without_declaration() {
        assert_eq!(to_utf8("<t>中文</t>".as_bytes()), "<t>中文</t>");
    }

    #[test]
    fn strips_utf8_bom() {
        assert_eq!(to_utf8(b"\xEF\xBB\xBF<t>a</t>"), "<t>a</t>");
    }

    #[test]
    fn decodes_iso_8859_1_by_declaration() {
        let bytes = b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><t>caf\xE9</t>";
        assert!(to_utf8(bytes).contains("<t>café</t>"));
    }

    #[test]
    fn decodes_big5_fixture() {
        assert!(to_utf8(BIG5_FIXTURE).contains("<title>中文標題</title>"));
    }

    #[test]
    fn unknown_label_falls_back_to_utf8() {
        let bytes = "<?xml version=\"1.0\" encoding=\"x-no-such-label\"?><t>中</t>".as_bytes();
        assert!(to_utf8(bytes).contains("<t>中</t>"));
    }
}
