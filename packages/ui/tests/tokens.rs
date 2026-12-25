use std::collections::HashMap;

const STYLE: &str = include_str!("../static/style.css");
const DARK_QUERY: &str = "@media (prefers-color-scheme: dark)";
const ROOT: &str = ":root";
const COLOR_PREFIX: &str = "--color-";
const MAX_REFERENCE_DEPTH: usize = 8;
const TEXT_CONTRAST: f64 = 4.5;
const NON_TEXT_CONTRAST: f64 = 3.0;

type Tokens = HashMap<String, String>;
type Rgb = [u8; 3];

struct Mode {
    name: &'static str,
    tokens: Tokens,
}

impl Mode {
    fn color(&self, token: &str) -> Rgb {
        resolve(&self.tokens, &format!("{COLOR_PREFIX}{token}"), 0)
    }

    fn contrast(&self, foreground: &str, background: &str) -> f64 {
        contrast(self.color(foreground), self.color(background))
    }

    fn assert_contrast(&self, pair: (&str, &str), minimum: f64) {
        let (foreground, background) = pair;
        let ratio = self.contrast(foreground, background);
        assert!(
            ratio >= minimum,
            "{} {foreground} on {background}: {ratio:.2} < {minimum}",
            self.name
        );
    }
}

fn body_after<'a>(css: &'a str, marker: &str) -> &'a str {
    let start = css
        .find(marker)
        .unwrap_or_else(|| panic!("missing {marker}"))
        + marker.len();
    let open = start + css[start..].find('{').expect("block opens");
    let close = open + css[open..].find('}').expect("block closes");
    &css[open + 1..close]
}

fn color_declarations(body: &str) -> Tokens {
    body.split(';')
        .filter_map(|declaration| declaration.split_once(':'))
        .map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned()))
        .filter(|(name, _)| name.starts_with(COLOR_PREFIX))
        .collect()
}

fn modes() -> [Mode; 2] {
    let dark_start = STYLE.find(DARK_QUERY).expect("dark block exists");
    let light = color_declarations(body_after(&STYLE[..dark_start], ROOT));
    let mut dark = light.clone();
    dark.extend(color_declarations(body_after(&STYLE[dark_start..], ROOT)));
    [
        Mode {
            name: "light",
            tokens: light,
        },
        Mode {
            name: "dark",
            tokens: dark,
        },
    ]
}

fn resolve(tokens: &Tokens, name: &str, depth: usize) -> Rgb {
    assert!(depth < MAX_REFERENCE_DEPTH, "reference loop at {name}");
    let value = tokens
        .get(name)
        .unwrap_or_else(|| panic!("undefined {name}"));
    match value
        .strip_prefix("var(")
        .and_then(|reference| reference.strip_suffix(')'))
    {
        Some(reference) => resolve(tokens, reference.trim(), depth + 1),
        None => parse_hex(value),
    }
}

fn parse_hex(value: &str) -> Rgb {
    let digits = value
        .strip_prefix('#')
        .unwrap_or_else(|| panic!("{value} is not a hex color"));
    let expanded: String = match digits.len() {
        3 => digits.chars().flat_map(|digit| [digit, digit]).collect(),
        6 => digits.to_owned(),
        _ => panic!("{value} is not a hex color"),
    };
    let channel = |index: usize| {
        u8::from_str_radix(&expanded[index * 2..index * 2 + 2], 16)
            .unwrap_or_else(|_| panic!("{value} is not a hex color"))
    };
    [channel(0), channel(1), channel(2)]
}

fn linear(channel: u8) -> f64 {
    let scaled = f64::from(channel) / 255.0;
    if scaled <= 0.04045 {
        return scaled / 12.92;
    }
    ((scaled + 0.055) / 1.055).powf(2.4)
}

fn luminance(color: Rgb) -> f64 {
    let [red, green, blue] = color.map(linear);
    0.2126 * red + 0.7152 * green + 0.0722 * blue
}

fn contrast(first: Rgb, second: Rgb) -> f64 {
    let (first, second) = (luminance(first), luminance(second));
    let (lighter, darker) = (first.max(second), first.min(second));
    (lighter + 0.05) / (darker + 0.05)
}

#[test]
fn every_color_token_resolves_to_a_hex_color_in_both_modes() {
    for mode in modes() {
        assert!(!mode.tokens.is_empty());
        for name in mode.tokens.keys() {
            resolve(&mode.tokens, name, 0);
        }
    }
}

#[test]
fn text_muted_accent_and_focus_meet_aa_on_the_background_in_both_modes() {
    for mode in modes() {
        for token in ["text", "muted", "accent", "focus"] {
            mode.assert_contrast((token, "bg"), TEXT_CONTRAST);
        }
    }
}

#[test]
fn text_meets_aa_on_the_surface_in_both_modes() {
    for mode in modes() {
        mode.assert_contrast(("text", "surface"), TEXT_CONTRAST);
    }
}

#[test]
fn muted_text_differs_from_text_by_at_least_three_to_one_in_both_modes() {
    for mode in modes() {
        mode.assert_contrast(("muted", "text"), NON_TEXT_CONTRAST);
    }
}

#[test]
fn focus_ring_stands_out_from_the_surface_in_both_modes() {
    for mode in modes() {
        mode.assert_contrast(("focus", "surface"), NON_TEXT_CONTRAST);
    }
}

#[test]
fn dark_mode_overrides_some_colors_and_inherits_the_rest_from_root() {
    let [light, dark] = modes();
    assert_ne!(light.color("bg"), dark.color("bg"));
    assert_ne!(light.color("accent"), dark.color("accent"));
    assert_eq!(light.tokens.len(), dark.tokens.len());
}

#[test]
fn focus_resolves_to_the_accent_of_each_mode() {
    for mode in modes() {
        assert_eq!(mode.color("focus"), mode.color("accent"), "{}", mode.name);
    }
}

#[test]
fn contrast_matches_the_wcag_definition() {
    let black = [0, 0, 0];
    let white = [255, 255, 255];
    assert!((contrast(black, white) - 21.0).abs() < 1e-9);
    assert!((contrast(white, black) - 21.0).abs() < 1e-9);
    assert!((contrast(white, white) - 1.0).abs() < 1e-9);
    assert!((contrast(parse_hex("#111111"), white) - 18.88).abs() < 0.01);
    assert!((contrast(parse_hex("#da291c"), white) - 4.87).abs() < 0.01);
    assert!((contrast(parse_hex("#e54337"), parse_hex("#121212")) - 4.63).abs() < 0.01);
}

#[test]
fn hex_colors_parse_in_long_and_short_form() {
    assert_eq!(parse_hex("#da291c"), [0xda, 0x29, 0x1c]);
    assert_eq!(parse_hex("#fa0"), [0xff, 0xaa, 0x00]);
}

#[test]
fn icons_are_on_white_in_both_modes() {
    for mode in modes() {
        assert_eq!(mode.color("icon"), [0xff, 0xff, 0xff], "{}", mode.name);
    }
}
