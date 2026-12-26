use html5ever::tokenizer::TokenSinkResult;
use html5ever::tokenizer::states::{RawKind, Rawtext, Rcdata, ScriptData};

pub(crate) fn raw_kind(name: &str) -> Option<RawKind> {
    match name {
        "script" => Some(ScriptData),
        "style" | "iframe" | "noscript" => Some(Rawtext),
        _ => None,
    }
}

pub(crate) fn raw_state(name: &str) -> TokenSinkResult<()> {
    match name {
        "xmp" | "noembed" | "noframes" => TokenSinkResult::RawData(Rawtext),
        "textarea" | "title" => TokenSinkResult::RawData(Rcdata),
        "plaintext" => TokenSinkResult::Plaintext,
        _ => raw_kind(name).map_or(TokenSinkResult::Continue, TokenSinkResult::RawData),
    }
}
