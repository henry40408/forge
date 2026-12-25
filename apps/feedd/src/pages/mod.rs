pub mod articles;
pub mod filters;
#[cfg(test)]
mod full_text_tests;
pub mod home;
pub mod search;
pub mod site;
pub mod subscriptions;

use ui::{Lang, Text};

fn numbered(text: Text, number: usize, lang: Lang) -> String {
    text.get(lang).replace("{n}", &number.to_string())
}
