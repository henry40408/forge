const SIGNATURES: &[(&[u8], ImageType)] = &[
    (b"\x89PNG\r\n\x1a\n", ImageType::Png),
    (b"GIF87a", ImageType::Gif),
    (b"GIF89a", ImageType::Gif),
    (b"\xFF\xD8\xFF", ImageType::Jpeg),
    (b"\x00\x00\x01\x00", ImageType::Ico),
];
const UTF8_BOM: &[u8] = b"\xEF\xBB\xBF";
const SVG_WINDOW: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageType {
    Png,
    Gif,
    Jpeg,
    WebP,
    Avif,
    Svg,
    Ico,
}

impl ImageType {
    pub fn mime(self) -> &'static str {
        match self {
            ImageType::Png => "image/png",
            ImageType::Gif => "image/gif",
            ImageType::Jpeg => "image/jpeg",
            ImageType::WebP => "image/webp",
            ImageType::Avif => "image/avif",
            ImageType::Svg => "image/svg+xml",
            ImageType::Ico => "image/x-icon",
        }
    }
}

pub fn sniff(bytes: &[u8]) -> Option<ImageType> {
    signature_type(bytes)
        .or_else(|| is_avif(bytes).then_some(ImageType::Avif))
        .or_else(|| is_svg(bytes).then_some(ImageType::Svg))
}

fn signature_type(bytes: &[u8]) -> Option<ImageType> {
    SIGNATURES
        .iter()
        .find(|(magic, _)| bytes.starts_with(magic))
        .map(|(_, kind)| *kind)
        .or_else(|| is_webp(bytes).then_some(ImageType::WebP))
}

fn is_webp(bytes: &[u8]) -> bool {
    bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP".as_slice())
}

fn is_avif(bytes: &[u8]) -> bool {
    if bytes.get(4..8) != Some(b"ftyp".as_slice()) {
        return false;
    }
    let end = box_len(bytes).min(bytes.len());
    let Some(major) = bytes.get(8..12).filter(|_| end >= 12) else {
        return false;
    };
    let compatible = bytes.get(16..end).unwrap_or_default();
    std::iter::once(major)
        .chain(
            compatible
                .as_chunks::<4>()
                .0
                .iter()
                .map(<[u8; 4]>::as_slice),
        )
        .any(is_avif_brand)
}

fn box_len(bytes: &[u8]) -> usize {
    bytes
        .first_chunk::<4>()
        .map_or(0, |length| u32::from_be_bytes(*length) as usize)
}

fn is_avif_brand(brand: &[u8]) -> bool {
    brand == b"avif" || brand == b"avis"
}

fn is_svg(bytes: &[u8]) -> bool {
    let body = bytes.strip_prefix(UTF8_BOM).unwrap_or(bytes);
    let window = &body[..body.len().min(SVG_WINDOW)];
    let text = String::from_utf8_lossy(window);
    root_element(&text).is_some_and(is_svg_tag)
}

fn root_element(mut text: &str) -> Option<&str> {
    loop {
        text = text.trim_start();
        if text.starts_with("<?") {
            text = skip_past(text, "?>")?;
        } else if text.starts_with("<!--") {
            text = skip_past(text, "-->")?;
        } else if starts_with_ignore_case(text, "<!doctype") {
            text = skip_past(text, ">")?;
        } else {
            return Some(text);
        }
    }
}

fn skip_past<'a>(text: &'a str, end: &str) -> Option<&'a str> {
    text.find(end).map(|index| &text[index + end.len()..])
}

fn is_svg_tag(text: &str) -> bool {
    starts_with_ignore_case(text, "<svg")
        && text[4..].starts_with(|character: char| {
            character.is_ascii_whitespace() || character == '>' || character == '/'
        })
}

fn starts_with_ignore_case(text: &str, prefix: &str) -> bool {
    text.get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ftyp(major: &[u8; 4], compatible: &[&[u8; 4]]) -> Vec<u8> {
        let mut bytes = Vec::new();
        let length = 16 + 4 * compatible.len();
        bytes.extend_from_slice(&(length as u32).to_be_bytes());
        bytes.extend_from_slice(b"ftyp");
        bytes.extend_from_slice(major);
        bytes.extend_from_slice(&[0, 0, 0, 0]);
        for brand in compatible {
            bytes.extend_from_slice(*brand);
        }
        bytes
    }

    #[test]
    fn sniff_table() {
        let cases: Vec<(&str, Vec<u8>, Option<ImageType>)> = vec![
            (
                "png",
                b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec(),
                Some(ImageType::Png),
            ),
            ("png truncated", b"\x89PNG\r\n".to_vec(), None),
            ("gif87a", b"GIF87a\x01\x00".to_vec(), Some(ImageType::Gif)),
            ("gif89a", b"GIF89a\x01\x00".to_vec(), Some(ImageType::Gif)),
            ("gif truncated", b"GIF89".to_vec(), None),
            (
                "jpeg",
                b"\xFF\xD8\xFF\xE0\x00\x10JFIF".to_vec(),
                Some(ImageType::Jpeg),
            ),
            ("jpeg truncated", b"\xFF\xD8".to_vec(), None),
            (
                "ico",
                b"\x00\x00\x01\x00\x01\x00".to_vec(),
                Some(ImageType::Ico),
            ),
            (
                "webp",
                b"RIFF\x24\x00\x00\x00WEBPVP8 ".to_vec(),
                Some(ImageType::WebP),
            ),
            ("webp truncated", b"RIFF\x24\x00\x00\x00WEB".to_vec(), None),
            (
                "riff wave is not webp",
                b"RIFF\x24\x00\x00\x00WAVEfmt ".to_vec(),
                None,
            ),
            ("avif major avif", ftyp(b"avif", &[]), Some(ImageType::Avif)),
            ("avif major avis", ftyp(b"avis", &[]), Some(ImageType::Avif)),
            (
                "avif compatible avif",
                ftyp(b"mif1", &[b"miaf", b"avif"]),
                Some(ImageType::Avif),
            ),
            (
                "avif compatible avis",
                ftyp(b"mif1", &[b"avis"]),
                Some(ImageType::Avif),
            ),
            ("heic is not avif", ftyp(b"heic", &[b"mif1"]), None),
            (
                "ftyp box cut before brand",
                b"\x00\x00\x00\x0Cftyp".to_vec(),
                None,
            ),
            (
                "ftyp truncated before major brand",
                b"\x00\x00\x00\x1Cftypav".to_vec(),
                None,
            ),
            (
                "svg",
                b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>".to_vec(),
                Some(ImageType::Svg),
            ),
            (
                "svg uppercase",
                b"<SVG></SVG>".to_vec(),
                Some(ImageType::Svg),
            ),
            (
                "svg with bom",
                b"\xEF\xBB\xBF<svg></svg>".to_vec(),
                Some(ImageType::Svg),
            ),
            (
                "svg with whitespace",
                b" \r\n\t<svg/>".to_vec(),
                Some(ImageType::Svg),
            ),
            (
                "svg with xml declaration",
                b"<?xml version=\"1.0\"?>\n<svg/>".to_vec(),
                Some(ImageType::Svg),
            ),
            (
                "svg with comment and doctype",
                b"<!-- x --><!DOCTYPE svg><svg/>".to_vec(),
                Some(ImageType::Svg),
            ),
            (
                "svg with bom and declaration",
                b"\xEF\xBB\xBF<?xml?>\n<svg/>".to_vec(),
                Some(ImageType::Svg),
            ),
            ("svg tag name prefix only", b"<svgx></svgx>".to_vec(), None),
            ("svg truncated", b"<svg".to_vec(), None),
            ("svg comment unterminated", b"<!-- <svg/>".to_vec(), None),
            (
                "html is rejected",
                b"<!DOCTYPE html><html><svg/></html>".to_vec(),
                None,
            ),
            (
                "html with svg in body",
                b"<html><body><svg/></body></html>".to_vec(),
                None,
            ),
            (
                "html comment then html",
                b"<!-- x --><html><svg/>".to_vec(),
                None,
            ),
            ("polyglot gif then html", b"<html>GIF89a".to_vec(), None),
            ("plain text", b"hello world".to_vec(), None),
            ("empty", Vec::new(), None),
        ];
        for (name, bytes, expected) in cases {
            assert_eq!(sniff(&bytes), expected, "{name}");
        }
    }

    #[test]
    fn mime_matches_each_type() {
        assert_eq!(ImageType::Png.mime(), "image/png");
        assert_eq!(ImageType::Avif.mime(), "image/avif");
        assert_eq!(ImageType::Svg.mime(), "image/svg+xml");
        assert_eq!(ImageType::Ico.mime(), "image/x-icon");
    }
}
