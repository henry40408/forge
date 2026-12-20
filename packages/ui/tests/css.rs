use ui::CLASSES;

const STYLE: &str = include_str!("../static/style.css");
const DARK_QUERY: &str = "@media (prefers-color-scheme: dark)";
const ROOT: &str = ":root";
const COLOR_FUNCTIONS: &[&str] = &[
    "rgb",
    "rgba",
    "hsl",
    "hsla",
    "hwb",
    "lab",
    "lch",
    "oklab",
    "oklch",
    "color",
    "color-mix",
];
const NAMED_COLORS: &str = "aliceblue antiquewhite aqua aquamarine azure beige bisque black \
blanchedalmond blue blueviolet brown burlywood cadetblue chartreuse chocolate coral \
cornflowerblue cornsilk crimson cyan darkblue darkcyan darkgoldenrod darkgray darkgreen \
darkgrey darkkhaki darkmagenta darkolivegreen darkorange darkorchid darkred darksalmon \
darkseagreen darkslateblue darkslategray darkslategrey darkturquoise darkviolet deeppink \
deepskyblue dimgray dimgrey dodgerblue firebrick floralwhite forestgreen fuchsia gainsboro \
ghostwhite gold goldenrod gray green greenyellow grey honeydew hotpink indianred indigo ivory \
khaki lavender lavenderblush lawngreen lemonchiffon lightblue lightcoral lightcyan \
lightgoldenrodyellow lightgray lightgreen lightgrey lightpink lightsalmon lightseagreen \
lightskyblue lightslategray lightslategrey lightsteelblue lightyellow lime limegreen linen \
magenta maroon mediumaquamarine mediumblue mediumorchid mediumpurple mediumseagreen \
mediumslateblue mediumspringgreen mediumturquoise mediumvioletred midnightblue mintcream \
mistyrose moccasin navajowhite navy oldlace olive olivedrab orange orangered orchid \
palegoldenrod palegreen paleturquoise palevioletred papayawhip peachpuff peru pink plum \
powderblue purple rebeccapurple red rosybrown royalblue saddlebrown salmon sandybrown seagreen \
seashell sienna silver skyblue slateblue slategray slategrey snow springgreen steelblue tan \
teal thistle tomato turquoise violet wheat white whitesmoke yellow yellowgreen canvas \
canvastext linktext visitedtext activetext buttonface buttontext field fieldtext highlight \
highlighttext graytext mark marktext";

struct Allowed {
    selector: &'static str,
    property: &'static str,
    literal: &'static str,
}

const ALLOWED_LITERALS: &[Allowed] = &[
    Allowed {
        selector: "",
        property: "@media",
        literal: "48rem",
    },
    Allowed {
        selector: ".visually-hidden",
        property: "width",
        literal: "1px",
    },
    Allowed {
        selector: ".visually-hidden",
        property: "height",
        literal: "1px",
    },
    Allowed {
        selector: ".visually-hidden",
        property: "clip-path",
        literal: "50%",
    },
    Allowed {
        selector: "",
        property: "width",
        literal: "100%",
    },
    Allowed {
        selector: "",
        property: "max-width",
        literal: "100%",
    },
    Allowed {
        selector: "",
        property: "flex-basis",
        literal: "100%",
    },
    Allowed {
        selector: "",
        property: "text-size-adjust",
        literal: "100%",
    },
    Allowed {
        selector: "",
        property: "-webkit-text-size-adjust",
        literal: "100%",
    },
    Allowed {
        selector: "body > header",
        property: "padding",
        literal: "100%",
    },
    Allowed {
        selector: "[popover]",
        property: "max-height",
        literal: "100%",
    },
];

struct Declaration {
    property: String,
    value: String,
}

struct Rule {
    media: Option<String>,
    selectors: Vec<String>,
    declarations: Vec<Declaration>,
}

struct Literal {
    selector: String,
    property: String,
    text: String,
}

fn rules() -> Vec<Rule> {
    parse(STYLE, None)
}

fn parse(css: &str, media: Option<&str>) -> Vec<Rule> {
    let mut rules = Vec::new();
    let mut rest = css;
    while let Some(open) = rest.find('{') {
        let close = matching_brace(rest, open);
        let prelude = rest[..open].trim();
        let body = &rest[open + 1..close];
        if prelude.starts_with('@') {
            rules.extend(parse(body, Some(prelude)));
        } else {
            rules.push(rule(prelude, body, media));
        }
        rest = &rest[close + 1..];
    }
    rules
}

fn matching_brace(text: &str, open: usize) -> usize {
    let mut depth = 0;
    for (offset, character) in text[open..].char_indices() {
        match character {
            '{' => depth += 1,
            '}' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return open + offset;
        }
    }
    panic!("unbalanced braces")
}

fn rule(prelude: &str, body: &str, media: Option<&str>) -> Rule {
    Rule {
        media: media.map(str::to_owned),
        selectors: prelude
            .split(',')
            .map(|selector| selector.trim().to_owned())
            .collect(),
        declarations: body
            .split(';')
            .filter_map(|part| part.split_once(':'))
            .map(|(property, value)| Declaration {
                property: property.trim().to_owned(),
                value: value.trim().to_owned(),
            })
            .collect(),
    }
}

fn is_root(rule: &Rule) -> bool {
    rule.selectors == [ROOT]
}

fn selects(rule: &Rule, selector: &str) -> bool {
    rule.selectors.iter().any(|candidate| candidate == selector)
}

fn only_selects(rule: &Rule, selector: &str) -> bool {
    rule.selectors == [selector]
}

fn styles(selector: &str, property: &str, value: &str) -> bool {
    rules().iter().any(|rule| {
        selects(rule, selector)
            && rule
                .declarations
                .iter()
                .any(|declaration| declaration.property == property && declaration.value == value)
    })
}

fn class_names(selector: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = selector;
    while let Some(dot) = rest.find('.') {
        let after = &rest[dot + 1..];
        let end = after
            .find(|character: char| !(character.is_ascii_alphanumeric() || character == '-'))
            .unwrap_or(after.len());
        names.push(after[..end].to_owned());
        rest = &after[end..];
    }
    names
}

fn used_classes() -> Vec<String> {
    rules()
        .iter()
        .flat_map(|rule| &rule.selectors)
        .flat_map(|selector| class_names(selector))
        .collect()
}

fn position_of(rules: &[Rule], selector: &str) -> usize {
    rules
        .iter()
        .position(|rule| selects(rule, selector))
        .unwrap_or_else(|| panic!("no rule selects {selector}"))
}

fn without_var_calls(value: &str) -> String {
    let mut kept = String::new();
    let mut depth = 0;
    let mut rest = value;
    while !rest.is_empty() {
        if depth == 0 && rest.starts_with("var(") {
            depth = 1;
            rest = &rest[4..];
            continue;
        }
        let character = rest.chars().next().unwrap();
        rest = &rest[character.len_utf8()..];
        match (depth, character) {
            (0, _) => kept.push(character),
            (_, '(') => depth += 1,
            (_, ')') => depth -= 1,
            _ => {}
        }
    }
    kept
}

fn tokens(value: &str) -> Vec<String> {
    without_var_calls(value)
        .split(|character: char| character.is_whitespace() || ",()/*:;".contains(character))
        .filter(|token| !token.is_empty())
        .map(str::to_owned)
        .collect()
}

fn has_unit(token: &str) -> bool {
    let number_end = token
        .find(|character: char| !(character.is_ascii_digit() || ".+-".contains(character)))
        .unwrap_or(token.len());
    let (number, unit) = token.split_at(number_end);
    number.chars().any(|character| character.is_ascii_digit()) && !unit.is_empty()
}

fn is_color(token: &str) -> bool {
    let lowered = token.to_ascii_lowercase();
    token.starts_with('#')
        || COLOR_FUNCTIONS.contains(&lowered.as_str())
        || NAMED_COLORS.split_whitespace().any(|name| name == lowered)
}

fn is_literal(token: &str) -> bool {
    is_color(token) || has_unit(token)
}

fn literals_in(selector: &str, property: &str, value: &str) -> Vec<Literal> {
    tokens(value)
        .into_iter()
        .filter(|token| is_literal(token))
        .map(|text| Literal {
            selector: selector.to_owned(),
            property: property.to_owned(),
            text,
        })
        .collect()
}

fn literals_outside_root() -> Vec<Literal> {
    let mut found = Vec::new();
    for rule in rules().iter().filter(|rule| !is_root(rule)) {
        let selector = rule.selectors.join(", ");
        if let Some(media) = &rule.media {
            found.extend(literals_in("", "@media", media));
        }
        for declaration in &rule.declarations {
            found.extend(literals_in(
                &selector,
                &declaration.property,
                &declaration.value,
            ));
        }
    }
    found
}

fn is_allowed(literal: &Literal, allowed: &Allowed) -> bool {
    literal.text == allowed.literal
        && literal.property == allowed.property
        && (allowed.selector.is_empty() || literal.selector == allowed.selector)
}

fn is_listed(literal: &Literal) -> bool {
    ALLOWED_LITERALS
        .iter()
        .any(|allowed| is_allowed(literal, allowed))
}

fn describe(literal: &Literal) -> String {
    format!(
        "{} {{ {}: {} }}",
        literal.selector, literal.property, literal.text
    )
}

#[test]
fn dark_mode_overrides_only_color_tokens_under_the_system_setting() {
    let rules = rules();
    let dark: Vec<&Rule> = rules
        .iter()
        .filter(|rule| rule.media.as_deref() == Some(DARK_QUERY))
        .collect();
    assert_eq!(dark.len(), 1);
    assert!(is_root(dark[0]));
    assert!(!dark[0].declarations.is_empty());
    for declaration in &dark[0].declarations {
        assert!(
            declaration.property.starts_with("--color-"),
            "{}",
            declaration.property
        );
    }
}

#[test]
fn no_class_selector_exists_outside_the_contract() {
    for name in used_classes() {
        assert!(CLASSES.contains(&name.as_str()), ".{name}");
    }
}

#[test]
fn every_contract_class_is_styled() {
    let used = used_classes();
    for name in CLASSES {
        assert!(used.iter().any(|used| used == name), ".{name}");
    }
}

#[test]
fn stylesheet_loads_nothing_from_outside() {
    for forbidden in ["@import", "url(", "http"] {
        assert!(!STYLE.contains(forbidden), "{forbidden}");
    }
}

#[test]
fn only_the_icon_letter_is_centered() {
    for rule in rules() {
        for declaration in rule
            .declarations
            .iter()
            .filter(|d| d.property == "text-align")
        {
            if declaration.value == "center" {
                assert!(only_selects(&rule, ".icon"), "{:?}", rule.selectors);
            }
        }
    }
}

#[test]
fn text_is_never_justified() {
    for rule in rules() {
        for declaration in rule
            .declarations
            .iter()
            .filter(|d| d.property == "text-align")
        {
            assert_ne!(declaration.value, "justify", "{:?}", rule.selectors);
        }
    }
}

#[test]
fn hover_never_colors_anything_with_the_accent() {
    for rule in rules() {
        if !rule
            .selectors
            .iter()
            .any(|selector| selector.contains(":hover"))
        {
            continue;
        }
        for declaration in &rule.declarations {
            assert!(
                !declaration.value.contains("--color-accent")
                    && !declaration.value.contains("--color-focus"),
                "{:?} {}",
                rule.selectors,
                declaration.property
            );
        }
    }
}

const GROUP: &str = ".group";
const UNPRESSED: &str = ".group > button[aria-pressed=\"false\"]";
const PRESSED: &str = ".group > button[aria-pressed=\"true\"]";

fn group_rules() -> Vec<Rule> {
    rules()
        .into_iter()
        .filter(|rule| {
            rule.selectors
                .iter()
                .any(|selector| selector.starts_with(GROUP))
        })
        .collect()
}

#[test]
fn group_wraps_with_equal_gaps() {
    assert!(styles(GROUP, "display", "flex"));
    assert!(styles(GROUP, "flex-wrap", "wrap"));
    assert!(styles(GROUP, "gap", "var(--space-2)"));
    for rule in group_rules() {
        for declaration in &rule.declarations {
            assert!(
                declaration.property != "row-gap" && declaration.property != "column-gap",
                "{:?}",
                rule.selectors
            );
        }
    }
}

#[test]
fn group_pressed_state_swaps_text_and_background() {
    assert!(styles(UNPRESSED, "background", "var(--color-bg)"));
    assert!(styles(UNPRESSED, "color", "var(--color-text)"));
    let pressed_hover = format!("{PRESSED}:hover");
    assert!(styles(&pressed_hover, "background", "var(--color-text)"));
    assert!(styles(&pressed_hover, "color", "var(--color-bg)"));
    for rule in group_rules() {
        assert!(
            !rule.selectors.iter().any(|selector| selector == PRESSED),
            "the pressed button keeps the default solid button"
        );
        for declaration in &rule.declarations {
            assert!(
                !declaration.value.contains("--color-accent"),
                "{:?} {}",
                rule.selectors,
                declaration.property
            );
        }
    }
}

#[test]
fn list_keeps_a_gap_after_its_last_rule() {
    assert!(styles(".list", "margin-bottom", "var(--space-5)"));
    let all = rules();
    let shared = all
        .iter()
        .position(|rule| selects(rule, ".list") && selects(rule, ".stack"))
        .expect("no rule shares .list and .stack");
    let own = all
        .iter()
        .position(|rule| {
            only_selects(rule, ".list")
                && rule
                    .declarations
                    .iter()
                    .any(|declaration| declaration.property == "margin-bottom")
        })
        .expect("no rule gives .list a margin-bottom");
    assert!(shared < own, "the .list margin must come after margin: 0");
}

const POPOVER: &str = "[popover]";
const POPOVER_TOGGLE: &str = "button[popovertarget]";
const GUTTER_FALLBACK: &str = ", var(--gutter))";

fn declarations_of(selector: &str) -> Vec<(String, String)> {
    rules()
        .into_iter()
        .filter(|rule| only_selects(rule, selector))
        .flat_map(|rule| rule.declarations)
        .map(|declaration| (declaration.property, declaration.value))
        .collect()
}

fn declaration_index(declared: &[(String, String)], property: &str, value: &str) -> usize {
    declared
        .iter()
        .position(|(name, text)| name == property && text == value)
        .unwrap_or_else(|| panic!("{property}: {value} is not declared"))
}

#[test]
fn popover_without_an_anchor_falls_back_to_the_bottom_left_gutter() {
    let declared = declarations_of(POPOVER);
    let inset = declaration_index(
        &declared,
        "inset",
        "var(--gutter) auto var(--gutter) var(--gutter)",
    );
    let bottom = declaration_index(&declared, "bottom", "anchor(top, var(--gutter))");
    let left = declaration_index(&declared, "left", "anchor(left, var(--gutter))");
    assert!(inset < bottom);
    assert!(inset < left);
    for (property, value) in &declared {
        if value.contains("anchor(") {
            assert!(value.ends_with(GUTTER_FALLBACK), "{property}: {value}");
        }
    }
}

#[test]
fn popover_replaces_the_centered_default_of_the_user_agent() {
    assert!(styles(POPOVER, "align-self", "end"));
    assert!(styles(POPOVER, "justify-self", "start"));
    assert!(styles(POPOVER, "margin", "var(--space-1) 0"));
    let declared = declarations_of(POPOVER);
    let capped = declaration_index(&declared, "max-height", "calc(100% - 2 * var(--gutter))");
    let stretched = declaration_index(&declared, "max-height", "stretch");
    assert!(capped < stretched);
}

#[test]
fn popover_and_its_toggle_use_text_and_background_tokens_never_the_accent() {
    assert!(styles(POPOVER, "color", "var(--color-text)"));
    assert!(styles(POPOVER, "background", "var(--color-bg)"));
    assert!(styles(
        POPOVER,
        "border",
        "var(--rule-strong) solid var(--color-text)"
    ));
    assert!(styles(POPOVER_TOGGLE, "color", "var(--color-text)"));
    for rule in rules()
        .iter()
        .filter(|rule| rule.selectors.iter().any(|s| s.contains("popover")))
    {
        for declaration in &rule.declarations {
            assert!(
                !declaration.value.contains("--color-accent")
                    && !declaration.value.contains("--color-focus"),
                "{:?} {}",
                rule.selectors,
                declaration.property
            );
        }
    }
}

#[test]
fn position_try_bodies_never_become_rules() {
    let parsed = parse(
        "@position-try --note { left: var(--gutter); } p { margin: 0; }",
        None,
    );
    assert_eq!(parsed.len(), 1);
    assert!(only_selects(&parsed[0], "p"));
    assert!(STYLE.contains("@position-try --note-flush"));
    assert!(
        rules()
            .iter()
            .flat_map(|rule| &rule.selectors)
            .all(|selector| !selector.contains("note-flush"))
    );
}

#[test]
fn visited_links_keep_the_text_color_and_muted_rows_stay_gray() {
    let rules = rules();
    let visited = position_of(&rules, "a:visited");
    let muted = position_of(&rules, ".muted a:visited");
    assert!(visited < muted);
    let color = |rule: &Rule| {
        rule.declarations
            .iter()
            .find(|declaration| declaration.property == "color")
            .map(|declaration| declaration.value.clone())
    };
    assert_eq!(color(&rules[visited]).as_deref(), Some("var(--color-text)"));
    assert_eq!(color(&rules[muted]).as_deref(), Some("var(--color-muted)"));
}

#[test]
fn app_name_link_is_bold_and_plain_at_rest_and_underlined_on_hover() {
    let link = "body > header > a";
    let hover = "body > header > a:hover";
    assert!(styles(link, "font-size", "var(--text-lg)"));
    assert!(styles(link, "letter-spacing", "var(--tracking-tight)"));
    assert!(styles(link, "font-weight", "var(--weight-bold)"));
    assert!(styles(link, "text-decoration", "none"));
    assert!(styles(hover, "text-decoration", "underline"));
    assert!(styles(
        hover,
        "text-decoration-thickness",
        "var(--rule-strong)"
    ));
}

#[test]
fn every_value_outside_root_is_a_token_keyword_zero_or_listed_exception() {
    let unlisted: Vec<String> = literals_outside_root()
        .iter()
        .filter(|literal| !is_listed(literal))
        .map(describe)
        .collect();
    assert!(unlisted.is_empty(), "{unlisted:#?}");
}

#[test]
fn every_listed_exception_is_used() {
    let found = literals_outside_root();
    for allowed in ALLOWED_LITERALS {
        assert!(
            found.iter().any(|literal| is_allowed(literal, allowed)),
            "{} {} {}",
            allowed.selector,
            allowed.property,
            allowed.literal
        );
    }
}

#[test]
fn literal_scanner_flags_colors_and_lengths() {
    for flagged in [
        "#fff", "rgb", "hsl", "red", "RED", "1px", "0.5rem", "50%", "-2em", "3vw",
    ] {
        assert!(is_literal(flagged), "{flagged}");
    }
    for ignored in [
        "0",
        "1",
        "-1",
        "2",
        "none",
        "inherit",
        "transparent",
        "solid",
        "auto",
    ] {
        assert!(!is_literal(ignored), "{ignored}");
    }
    assert!(tokens("var(--space-2) var(--color-text)").is_empty());
    assert_eq!(tokens("calc(-1 * var(--space-3))"), ["calc", "-1"]);
}

#[test]
fn nothing_has_a_shadow_a_gradient_or_a_rounded_corner() {
    for rule in rules() {
        for declaration in &rule.declarations {
            let (property, value) = (&declaration.property, &declaration.value);
            let context = format!("{:?} {property}: {value}", rule.selectors);
            assert!(!property.contains("shadow"), "{context}");
            assert!(!value.contains("shadow"), "{context}");
            assert!(!value.contains("gradient"), "{context}");
            if property.ends_with("radius") {
                assert_eq!(value, "0", "{context}");
            }
        }
    }
}
