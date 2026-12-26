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
        selector: "",
        property: "@media",
        literal: "64rem",
    },
    Allowed {
        selector: "",
        property: "@media",
        literal: "30rem",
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
        selectors: selector_list(prelude),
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

fn selector_list(prelude: &str) -> Vec<String> {
    let mut selectors = vec![String::new()];
    let mut depth = 0;
    for character in prelude.chars() {
        match character {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                selectors.push(String::new());
                continue;
            }
            _ => {}
        }
        selectors.last_mut().unwrap().push(character);
    }
    selectors
        .iter()
        .map(|selector| selector.trim().to_owned())
        .collect()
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
    let shared = shared_list_position(&all);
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

const MEDIUM_QUERY: &str = "@media (min-width: 48rem)";
const WIDE_QUERY: &str = "@media (min-width: 64rem)";
const FIRST_LINK: &str = ".list > li > a:first-child";
const CELLS: &str = ".cells";
const CELLS_FORM: &str = ".cells > li > form";
const CELLS_BUTTON: &str = ".cells .group > button";
const REM_PIXELS: f64 = 16.0;
const MINIMUM_TARGET_PIXELS: f64 = 24.0;

fn in_query(rule: &Rule, query: &str) -> bool {
    rule.media.as_deref() == Some(query)
}

fn declares(rule: &Rule, property: &str, value: &str) -> bool {
    rule.declarations
        .iter()
        .any(|declaration| declaration.property == property && declaration.value == value)
}

fn declared_in(selector: &str, media: Option<&str>, property: &str, value: &str) -> bool {
    rules().iter().any(|rule| {
        only_selects(rule, selector)
            && rule.media.as_deref() == media
            && declares(rule, property, value)
    })
}

fn position_in(rules: &[Rule], selector: &str, media: Option<&str>) -> usize {
    rules
        .iter()
        .position(|rule| only_selects(rule, selector) && rule.media.as_deref() == media)
        .unwrap_or_else(|| panic!("no rule only selects {selector} in {media:?}"))
}

fn shared_list_position(rules: &[Rule]) -> usize {
    rules
        .iter()
        .position(|rule| selects(rule, ".list") && selects(rule, ".stack"))
        .expect("no rule shares .list and .stack")
}

fn is_cells_rule(rule: &Rule) -> bool {
    rule.selectors
        .iter()
        .any(|selector| selector.starts_with(CELLS))
}

fn cells_rules() -> Vec<Rule> {
    rules().into_iter().filter(is_cells_rule).collect()
}

fn root_token(name: &str) -> String {
    rules()
        .iter()
        .filter(|rule| is_root(rule) && rule.media.is_none())
        .flat_map(|rule| &rule.declarations)
        .find(|declaration| declaration.property == name)
        .map(|declaration| declaration.value.clone())
        .unwrap_or_else(|| panic!("{name} is not declared"))
}

fn root_token_number(name: &str, unit: &str) -> f64 {
    let value = root_token(name);
    value
        .strip_suffix(unit)
        .and_then(|number| number.parse().ok())
        .unwrap_or_else(|| panic!("{name}: {value} is not a number in {unit:?}"))
}

const CARD: &str = ".cards > li";
const LATER_CARD: &str = ".cards > li:nth-child(n + 7)";
const FIRST_CARD: &str = ".cards > li:nth-child(-n + 6)";
const CARD_TITLE: &str = ".cards h2";
const CARD_TEXT: &str = ".cards p:not(.meta)";

fn assert_declared(selector: &str, media: Option<&str>, expected: &[(&str, &str)]) {
    for (property, value) in expected {
        assert!(
            declared_in(selector, media, property, value),
            "{selector} in {media:?} lacks {property}: {value}"
        );
    }
}

fn values_of(selector: &str, property: &str) -> Vec<(Option<String>, String)> {
    rules()
        .into_iter()
        .filter(|rule| selects(rule, selector))
        .flat_map(|rule| {
            let media = rule.media;
            rule.declarations
                .into_iter()
                .filter(|declaration| declaration.property == property)
                .map(move |declaration| (media.clone(), declaration.value))
        })
        .collect()
}

#[test]
fn a_read_only_field_is_monospace_so_that_similar_letters_differ() {
    assert_declared(
        "input[readonly]",
        None,
        &[("font-family", "var(--font-mono)")],
    );
    let all = rules();
    let field = position_in(&all, "input", None);
    let read_only = position_in(&all, "input[readonly]", None);
    assert!(field < read_only, "the font of every input must come first");
}

#[test]
fn a_state_is_a_bold_line_after_a_filled_square() {
    assert_declared(
        ".state",
        None,
        &[
            ("display", "flex"),
            ("color", "var(--color-text)"),
            ("font-size", "var(--text-base)"),
            ("font-weight", "var(--weight-bold)"),
        ],
    );
    assert_declared(
        ".state::before",
        None,
        &[
            ("width", "var(--state-size)"),
            ("height", "var(--state-size)"),
            ("border", "var(--rule-strong) solid currentColor"),
            ("background", "currentColor"),
        ],
    );
}

#[test]
fn a_muted_state_is_gray_and_hollow_and_an_error_state_is_the_accent() {
    assert_declared(".state.muted", None, &[("color", "var(--color-muted)")]);
    assert_declared(".state.muted::before", None, &[("background", "none")]);
    assert_declared(".state.error", None, &[("color", "var(--color-accent)")]);
}

#[test]
fn a_state_paragraph_is_larger() {
    assert_declared(
        "p.state",
        None,
        &[
            ("margin-bottom", "var(--space-2)"),
            ("font-size", "var(--text-xl)"),
        ],
    );
}

#[test]
fn cards_are_a_plain_list_with_a_hair_rule_over_each_card() {
    assert_declared(
        ".cards",
        None,
        &[
            ("display", "grid"),
            ("gap", "var(--space-6)"),
            ("margin", "0"),
            ("padding", "0"),
            ("list-style", "none"),
        ],
    );
    assert_declared(
        CARD,
        None,
        &[
            ("min-width", "0"),
            ("border-top", "var(--rule-hair) solid var(--color-rule)"),
            ("overflow-wrap", "anywhere"),
        ],
    );
}

#[test]
fn cards_use_twelve_columns_from_the_medium_query() {
    assert_declared(
        ".cards",
        Some(MEDIUM_QUERY),
        &[("grid-template-columns", "var(--card-columns)")],
    );
    assert_eq!(root_token("--card-columns"), "repeat(12, minmax(0, 1fr))");
}

#[test]
fn cards_stay_in_a_single_column_on_narrow_screens() {
    for (selector, property) in [
        (".cards", "grid-template-columns"),
        (CARD, "grid-column"),
        (LATER_CARD, "grid-column"),
    ] {
        for (media, value) in values_of(selector, property) {
            assert!(media.is_some(), "{selector} {property}: {value}");
        }
    }
}

#[test]
fn cards_span_four_columns_and_three_after_the_sixth_when_wide() {
    assert_declared(CARD, Some(MEDIUM_QUERY), &[("grid-column", "span 4")]);
    assert_declared(LATER_CARD, Some(WIDE_QUERY), &[("grid-column", "span 3")]);
    assert_declared(
        ".cards",
        Some(WIDE_QUERY),
        &[("column-gap", "var(--space-5)")],
    );
    let all = rules();
    let medium = position_in(&all, CARD, Some(MEDIUM_QUERY));
    let wide = position_in(&all, LATER_CARD, Some(WIDE_QUERY));
    assert!(medium < wide, "the wide span must come last");
}

#[test]
fn the_first_six_cards_are_larger_under_a_strong_rule() {
    let medium = Some(MEDIUM_QUERY);
    assert_declared(
        FIRST_CARD,
        medium,
        &[("border-top", "var(--rule-strong) solid var(--color-text)")],
    );
    let first_text = ".cards > li:nth-child(-n + 6) p:not(.meta)";
    assert_declared(first_text, medium, &[("font-size", "var(--text-base)")]);
    assert_declared(CARD_TEXT, None, &[("font-size", "var(--text-sm)")]);
    assert_declared(CARD_TITLE, None, &[("font-size", "var(--text-lg)")]);
    let later_title = ".cards > li:nth-child(n + 7) h2";
    assert_declared(later_title, None, &[("font-size", "var(--text-base)")]);
}

fn places_cards(selectors: &str, property: &str) -> bool {
    let of_the_list_or_a_card = !selectors.trim_start_matches(CARD).contains(' ');
    property.starts_with("grid")
        || of_the_list_or_a_card && ["display", "gap", "column-gap", "row-gap"].contains(&property)
}

fn placement_of_cards() -> Vec<(Option<String>, String, String, String)> {
    let mut found = Vec::new();
    for rule in rules() {
        let selectors = rule.selectors.join(", ");
        if !selectors.contains(".cards") {
            continue;
        }
        for declaration in rule.declarations {
            if places_cards(&selectors, &declaration.property) {
                let entry = (
                    rule.media.clone(),
                    selectors.clone(),
                    declaration.property,
                    declaration.value,
                );
                found.push(entry);
            }
        }
    }
    found
}

#[test]
fn cards_keep_the_3_3_4_layout_and_no_other_placement() {
    let medium = Some(MEDIUM_QUERY);
    let wide = Some(WIDE_QUERY);
    let expected = [
        (None, ".cards", "display", "grid"),
        (None, ".cards", "gap", "var(--space-6)"),
        (
            medium,
            ".cards",
            "grid-template-columns",
            "var(--card-columns)",
        ),
        (medium, CARD, "grid-column", "span 4"),
        (wide, ".cards", "column-gap", "var(--space-5)"),
        (wide, LATER_CARD, "grid-column", "span 3"),
    ]
    .map(|(media, selector, property, value)| {
        (
            media.map(str::to_owned),
            selector.to_owned(),
            property.to_owned(),
            value.to_owned(),
        )
    });
    assert_eq!(placement_of_cards(), expected);
}

#[test]
fn no_rule_selects_both_numbers_and_cards() {
    for rule in rules() {
        let names: Vec<String> = rule
            .selectors
            .iter()
            .flat_map(|selector| class_names(selector))
            .collect();
        let shared =
            names.iter().any(|name| name == "numbers") && names.iter().any(|name| name == "cards");
        assert!(!shared, "{:?}", rule.selectors);
    }
}

#[test]
fn numbers_are_a_plain_list_with_a_hair_rule_over_each_number() {
    assert_declared(
        ".numbers",
        None,
        &[
            ("display", "grid"),
            ("gap", "var(--space-6)"),
            ("margin", "0"),
            ("padding", "0"),
            ("list-style", "none"),
        ],
    );
    assert_declared(
        ".numbers > li",
        None,
        &[
            ("padding-top", "var(--space-3)"),
            ("border-top", "var(--rule-hair) solid var(--color-rule)"),
        ],
    );
}

#[test]
fn numbers_drop_the_page_heading_spacing_and_underline_links_only_on_hover() {
    assert_declared(
        ".numbers h2",
        None,
        &[
            ("margin", "0"),
            ("padding", "0"),
            ("border", "0"),
            ("font-size", "var(--text-lg)"),
        ],
    );
    assert_declared(".numbers .meta", None, &[("margin", "var(--space-2) 0")]);
    assert_declared(".numbers h2 a", None, &[("text-decoration", "none")]);
    assert_declared(
        ".numbers h2 a:hover",
        None,
        &[("text-decoration", "underline")],
    );
}

#[test]
fn numbers_share_one_row_of_four_under_strong_rules_from_the_medium_query() {
    let medium = Some(MEDIUM_QUERY);
    assert_declared(
        ".numbers",
        medium,
        &[
            ("grid-template-columns", "repeat(4, var(--fill-track))"),
            ("column-gap", "var(--space-5)"),
        ],
    );
    assert_declared(
        ".numbers > li",
        medium,
        &[("border-top", "var(--rule-strong) solid var(--color-text)")],
    );
    for (media, value) in values_of(".numbers", "grid-template-columns") {
        assert!(media.is_some(), "one column when narrow, not {value}");
    }
    let all = rules();
    let narrow = position_in(&all, ".numbers > li", None);
    let wide = position_in(&all, ".numbers > li", medium);
    assert!(narrow < wide, "the strong rule must come last");
}

#[test]
fn only_a_muted_card_has_a_regular_weight_title() {
    let weighted: Vec<Rule> = rules()
        .into_iter()
        .filter(|rule| {
            rule.selectors
                .iter()
                .any(|s| s.starts_with(".cards") && s.contains("h2"))
        })
        .filter(|rule| {
            rule.declarations
                .iter()
                .any(|declaration| declaration.property == "font-weight")
        })
        .collect();
    assert_eq!(weighted.len(), 1);
    assert!(only_selects(&weighted[0], ".cards > .muted h2"));
    assert!(declares(
        &weighted[0],
        "font-weight",
        "var(--weight-regular)"
    ));
}

#[test]
fn card_titles_and_text_are_clamped_to_three_lines() {
    for selector in [CARD_TITLE, CARD_TEXT] {
        assert_declared(
            selector,
            None,
            &[
                ("display", "-webkit-box"),
                ("-webkit-box-orient", "vertical"),
                ("-webkit-line-clamp", "3"),
                ("overflow", "hidden"),
            ],
        );
    }
}

#[test]
fn card_titles_and_text_drop_the_page_heading_and_paragraph_spacing() {
    assert_declared(
        CARD_TITLE,
        None,
        &[("margin", "0"), ("padding", "0"), ("border", "0")],
    );
    assert_declared(CARD_TEXT, None, &[("margin", "0"), ("max-width", "none")]);
}

#[test]
fn the_underline_of_a_card_title_stays_inside_the_clamping_heading() {
    assert_declared(
        ".cards h2 a",
        None,
        &[("text-underline-offset", "var(--underline-offset-tight)")],
    );
}

#[test]
fn the_focus_ring_of_a_card_title_is_drawn_on_the_clamping_heading() {
    assert_declared(
        ".cards h2:has(a:focus-visible) a",
        None,
        &[("outline", "none")],
    );
    assert_declared(
        ".cards h2:has(a:focus-visible)",
        None,
        &[
            ("outline", "var(--focus-width) solid var(--color-focus)"),
            ("outline-offset", "var(--focus-offset)"),
        ],
    );
}

#[test]
fn card_meta_is_one_line_that_shortens_only_the_site_name() {
    assert_declared(".cards .meta", None, &[("display", "flex")]);
    assert_declared(
        ".cards .meta > a",
        None,
        &[
            ("overflow", "hidden"),
            ("text-overflow", "ellipsis"),
            ("white-space", "nowrap"),
        ],
    );
    assert_declared(".cards .meta > time", None, &[("flex", "none")]);
    assert_declared(".cards .meta .icon", None, &[("flex", "none")]);
}

#[test]
fn card_links_are_underlined_only_on_hover() {
    for link in [".cards h2 a", ".cards .meta > a"] {
        assert!(styles(link, "text-decoration", "none"), "{link}");
        let hover = format!("{link}:hover");
        assert!(styles(&hover, "text-decoration", "underline"), "{hover}");
    }
}

#[test]
fn stack_spaces_its_items_with_a_gap_and_has_no_sibling_margin() {
    assert!(styles(".stack", "display", "grid"));
    assert!(styles(".stack", "gap", "var(--space-6)"));
    assert!(styles(".stack > li > :last-child", "margin-bottom", "0"));
    for rule in rules() {
        let spaced_by_sibling = rule
            .selectors
            .iter()
            .any(|selector| selector.contains(".stack") && selector.contains('+'));
        assert!(!spaced_by_sibling, "{:?}", rule.selectors);
    }
}

#[test]
fn list_title_link_takes_the_free_width_only_from_the_medium_query() {
    let found: Vec<Rule> = rules()
        .into_iter()
        .filter(|rule| selects(rule, FIRST_LINK))
        .collect();
    assert!(!found.is_empty());
    for rule in &found {
        assert!(in_query(rule, MEDIUM_QUERY), "{:?}", rule.media);
        assert!(declares(rule, "flex", "1 1 0"));
    }
}

#[test]
fn cells_rules_follow_the_list_rules_of_equal_weight() {
    let all = rules();
    let list_rules = [
        shared_list_position(&all),
        position_in(&all, ".list > li", None),
        position_in(&all, ".list > li > div", None),
    ];
    let last_list_rule = list_rules.into_iter().max().unwrap();
    let cells: Vec<usize> = (0..all.len())
        .filter(|&index| is_cells_rule(&all[index]))
        .collect();
    assert!(!cells.is_empty());
    for index in cells {
        assert!(last_list_rule < index, "{:?}", all[index].selectors);
    }
}

#[test]
fn cells_form_fills_its_row_below_the_wide_query_and_sizes_itself_above_it() {
    assert!(declared_in(CELLS_FORM, None, "flex-basis", "100%"));
    assert!(declared_in(
        CELLS_FORM,
        Some(WIDE_QUERY),
        "flex-basis",
        "auto"
    ));
    let all = rules();
    let narrow = position_in(&all, CELLS_FORM, None);
    let wide = position_in(&all, CELLS_FORM, Some(WIDE_QUERY));
    assert!(narrow < wide, "the wide rule must come last");
}

#[test]
fn cells_change_only_the_form_outside_the_wide_query() {
    for rule in cells_rules()
        .iter()
        .filter(|rule| !in_query(rule, WIDE_QUERY))
    {
        assert!(only_selects(rule, CELLS_FORM), "{:?}", rule.selectors);
    }
}

#[test]
fn cells_place_their_parts_side_by_side_in_the_wide_query() {
    let wide = Some(WIDE_QUERY);
    assert!(declared_in(CELLS, wide, "max-width", "none"));
    assert!(declared_in(".cells > li", wide, "flex-wrap", "nowrap"));
    assert!(declared_in(".cells > li > div", wide, "flex", "1 1 0"));
    assert!(declared_in(CELLS_FORM, wide, "margin", "0"));
    assert!(declared_in(".cells .group", wide, "margin", "0"));
}

#[test]
fn compact_buttons_set_only_the_properties_their_height_is_computed_from() {
    let compact: Vec<Rule> = cells_rules()
        .into_iter()
        .filter(|rule| selects(rule, CELLS_BUTTON))
        .collect();
    assert!(!compact.is_empty());
    for rule in &compact {
        let properties: Vec<&str> = rule
            .declarations
            .iter()
            .map(|declaration| declaration.property.as_str())
            .collect();
        assert_eq!(properties, ["min-height", "padding", "font-size"]);
    }
}

#[test]
fn cells_never_set_colors_so_the_pressed_state_stays_with_group() {
    for rule in cells_rules() {
        for declaration in &rule.declarations {
            let (property, value) = (&declaration.property, &declaration.value);
            assert!(
                !property.contains("color")
                    && !property.starts_with("background")
                    && !value.contains("--color-"),
                "{:?} {property}: {value}",
                rule.selectors
            );
        }
    }
}

#[test]
fn compact_buttons_are_at_least_the_minimum_target_size_computed_from_tokens() {
    let wide = Some(WIDE_QUERY);
    assert!(declared_in(
        CELLS_BUTTON,
        wide,
        "font-size",
        "var(--text-sm)"
    ));
    assert!(declared_in(
        CELLS_BUTTON,
        wide,
        "padding",
        "0 var(--space-2)"
    ));
    assert!(declared_in(CELLS_BUTTON, wide, "min-height", "0"));
    assert!(styles("body", "line-height", "var(--leading-body)"));
    assert!(styles("button", "font", "inherit"));
    assert!(styles(
        "button",
        "border",
        "var(--rule-strong) solid var(--color-text)"
    ));
    let text = root_token_number("--text-sm", "rem") * REM_PIXELS;
    let line = text * root_token_number("--leading-body", "");
    let borders = 2.0 * root_token_number("--rule-strong", "px");
    let height = line + borders;
    assert!(height >= MINIMUM_TARGET_PIXELS, "{height}px");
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
fn footer_rule_is_as_wide_as_the_main_content() {
    assert!(styles(
        "body > footer",
        "width",
        "calc(min(100%, var(--page)) - 2 * var(--gutter))"
    ));
    assert!(styles("body > footer", "margin", "0 auto"));
    assert!(styles(
        "body > footer",
        "border-top",
        "var(--rule-hair) solid var(--color-rule)"
    ));
    assert!(styles("main", "max-width", "var(--page)"));
    assert!(styles(
        "main",
        "padding",
        "var(--space-6) var(--gutter) var(--space-8)"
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

const MENU_BUTTON: &str = "body > header > button[popovertarget]";
const CLOSED_MENU: &str = "body > header > nav[popover]:not(:popover-open)";
const OPEN_MENU: &str = "body > header > nav[popover]:popover-open";
const MENU_ROWS: &str = "body > header > nav:popover-open :is(a, button)";

#[test]
fn a_comma_inside_parentheses_does_not_split_a_selector() {
    let parsed = parse("nav :is(a, button), p { margin: 0; }", None);
    assert_eq!(parsed[0].selectors, ["nav :is(a, button)", "p"]);
}

#[test]
fn menu_button_is_hidden_only_from_the_medium_query() {
    assert_declared(MENU_BUTTON, Some(MEDIUM_QUERY), &[("display", "none")]);
    for (media, value) in values_of(MENU_BUTTON, "display") {
        assert!(
            media.is_some() || value != "none",
            "hidden on narrow screens"
        );
    }
}

#[test]
fn closed_menu_is_hidden_below_the_medium_query_and_inline_from_it() {
    assert_declared(CLOSED_MENU, None, &[("display", "none")]);
    assert_declared(CLOSED_MENU, Some(MEDIUM_QUERY), &[("display", "flex")]);
    let all = rules();
    let narrow = position_in(&all, CLOSED_MENU, None);
    let wide = position_in(&all, CLOSED_MENU, Some(MEDIUM_QUERY));
    assert!(narrow < wide, "the wide rule must come last");
}

#[test]
fn inline_menu_stays_on_the_baseline() {
    assert_declared(CLOSED_MENU, Some(MEDIUM_QUERY), &[("align-self", "auto")]);
}

#[test]
fn open_menu_does_not_clip_the_focus_ring() {
    assert_declared(
        "body > header > nav[popover]",
        None,
        &[("overflow", "visible")],
    );
}

#[test]
fn menu_button_draws_its_focus_ring_inside_away_from_the_bar_and_the_open_menu() {
    assert_declared(
        MENU_BUTTON,
        None,
        &[("outline-offset", "calc(-1 * var(--focus-width))")],
    );
}

#[test]
fn sign_out_row_is_as_wide_as_the_other_rows_of_the_open_menu() {
    assert_declared(
        "body > header > nav:popover-open > form",
        None,
        &[("max-width", "none")],
    );
}

#[test]
fn menu_button_and_open_menu_rows_are_at_least_the_control_height() {
    for selector in [MENU_BUTTON, MENU_ROWS] {
        assert_declared(selector, None, &[("min-height", "var(--control-height)")]);
    }
}

#[test]
fn open_menu_starts_below_the_bar_and_the_one_row_header() {
    assert_declared(
        OPEN_MENU,
        None,
        &[
            ("position", "absolute"),
            ("inset", "calc(var(--bar) + var(--control-height)) 0 auto 0"),
        ],
    );
}

#[test]
fn a_form_or_alert_in_an_article_keeps_a_gap_above() {
    assert!(styles(
        "article > :is(form, [role=\"alert\"], .meta ~ .meta)",
        "margin-top",
        "var(--space-5)"
    ));
}

#[test]
fn an_image_icon_is_its_light_version_on_the_icon_color_and_a_letter_is_not() {
    assert_eq!(
        values_of("img.icon", "background"),
        [(None, "var(--color-icon)".to_owned())]
    );
    assert_eq!(
        values_of("img.icon", "color-scheme"),
        [(None, "light".to_owned())]
    );
    assert_eq!(
        values_of(".icon", "background"),
        [(None, "var(--color-surface)".to_owned())]
    );
}

#[test]
fn a_disabled_button_is_gray_with_and_without_hover() {
    let expected = [
        ("border-color", "var(--color-rule)"),
        ("background", "var(--color-bg)"),
        ("color", "var(--color-muted)"),
        ("cursor", "not-allowed"),
    ];
    for selector in ["button:disabled", "button:disabled:hover"] {
        for (property, value) in expected {
            assert!(
                styles(selector, property, value),
                "{selector} lacks {property}: {value}"
            );
        }
    }
    let rules = rules();
    let disabled = rules
        .iter()
        .position(|rule| selects(rule, "button:disabled"));
    let hover = rules.iter().position(|rule| selects(rule, "button:hover"));
    assert!(hover < disabled);
}

#[test]
fn a_list_row_part_can_shrink_so_that_a_long_log_line_scrolls_inside_it() {
    assert_declared(".list > li > div", None, &[("min-width", "0")]);
}

#[test]
fn a_pick_label_has_no_margin_of_a_form_field() {
    assert_declared(".picks label", None, &[("margin", "0")]);
}

#[test]
fn only_a_pick_with_details_keeps_the_side_column() {
    let wide = Some("@media (min-width: 64rem)");
    let columns = "auto var(--fill-track) var(--aside-column)";
    assert_declared(
        ".picks > li:has(> .meta)",
        wide,
        &[("grid-template-columns", columns)],
    );
    assert!(!declared_in(
        ".picks > li",
        wide,
        "grid-template-columns",
        columns
    ));
}

#[test]
fn the_square_of_a_state_stays_on_the_first_line() {
    assert_declared(".state", None, &[("align-items", "flex-start")]);
    assert_declared(
        ".state::before",
        None,
        &[("margin-top", "var(--state-offset)")],
    );
}
