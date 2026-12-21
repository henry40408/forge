mod assets;
mod components;
#[cfg(feature = "contract")]
mod contract;
mod shell;

pub use assets::{local_time_href, reading_position_href, router, style_href};
pub use components::{fallback_icon, image_icon, time_element};
#[cfg(feature = "contract")]
pub use contract::assert_contract;
pub use shell::{Header, bare_page, escape, header, icon_label, page};

pub const PAGE_CSP: &str = "default-src 'none'; style-src 'self'; script-src 'self'; img-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

pub const CLASSES: &[&str] = &[
    "meta",
    "error",
    "group",
    "icon",
    "list",
    "muted",
    "stack",
    "split",
    "grid",
    "cells",
    "visually-hidden",
];
