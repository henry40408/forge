mod assets;
mod components;
#[cfg(feature = "contract")]
mod contract;
mod lang;
#[cfg(test)]
mod mark_tests;
mod shell;

pub use assets::{
    local_time_href, pick_rows_href, reading_position_href, refresh_on_return_href,
    replace_page_href, router, style_href,
};
pub use components::{fallback_icon, image_icon, mark, relative_time_element, time_element};
#[cfg(feature = "contract")]
pub use contract::{assert_contract, assert_no_chinese};
pub use lang::{Lang, Text};
pub use shell::{Header, Page, bare_page, escape, footer, header, icon_label, page};

pub const PAGE_CSP: &str = "default-src 'none'; style-src 'self'; script-src 'self'; connect-src 'self'; img-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

pub const CLASSES: &[&str] = &[
    "meta",
    "error",
    "group",
    "icon",
    "list",
    "muted",
    "stack",
    "split",
    "cards",
    "numbers",
    "cells",
    "picks",
    "bar",
    "visually-hidden",
    "state",
];
