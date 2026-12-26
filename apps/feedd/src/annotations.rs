use crate::footnotes::{
    Emitter, Piece, generated_close, generated_open, tokenize, without_fragment,
};
use html5ever::{LocalName, local_name};
use std::ops::Range;
use url::Url;

const ABBR_OPENING: &[u8] = b"<abbr";

pub(crate) struct Annotated {
    pub body: String,
    pub notes: Vec<String>,
}

struct Annotation {
    open: usize,
    phrase: Range<usize>,
    note: Range<usize>,
    close: usize,
}

pub(crate) fn extract(html: &str, base: Option<&Url>) -> Option<Annotated> {
    if !mentions_abbr(html) {
        return None;
    }
    let base = without_fragment(base?.clone());
    let pieces = tokenize(html);
    let annotations = find_annotations(&pieces);
    if annotations.is_empty() {
        return None;
    }
    Some(Annotated {
        body: rewrite_body(&pieces, &annotations, &base),
        notes: annotations
            .iter()
            .map(|annotation| render_note(&pieces[annotation.note.clone()]))
            .collect(),
    })
}

pub(crate) fn note_id(number: usize) -> String {
    format!("feedd-note-{number}")
}

fn mentions_abbr(html: &str) -> bool {
    html.as_bytes()
        .windows(ABBR_OPENING.len())
        .any(|window| window.eq_ignore_ascii_case(ABBR_OPENING))
}

fn find_annotations(pieces: &[Piece]) -> Vec<Annotation> {
    let closes = closing_positions(pieces);
    let mut annotations = Vec::new();
    let mut position = 0;
    while position < pieces.len() {
        match annotation_at(pieces, &closes, position) {
            Some(annotation) => {
                position = annotation.close + 1;
                annotations.push(annotation);
            }
            None => position += 1,
        }
    }
    annotations
}

fn closing_positions(pieces: &[Piece]) -> Vec<Option<usize>> {
    let mut closes = vec![None; pieces.len()];
    let mut spans = Vec::new();
    let mut divs = Vec::new();
    for (position, piece) in pieces.iter().enumerate() {
        match piece {
            Piece::Open(tag) if tag.name == local_name!("span") => spans.push(position),
            Piece::Open(tag) if tag.name == local_name!("div") => divs.push(position),
            Piece::Close(name) if *name == local_name!("span") => {
                if let Some(open) = spans.pop() {
                    closes[open] = Some(position);
                }
            }
            Piece::Close(name) if *name == local_name!("div") => {
                if let Some(open) = divs.pop() {
                    closes[open] = Some(position);
                }
            }
            _ => {}
        }
    }
    closes
}

fn annotation_at(pieces: &[Piece], closes: &[Option<usize>], open: usize) -> Option<Annotation> {
    if !is_open(&pieces[open], &local_name!("abbr")) {
        return None;
    }
    let phrase = children_after_blank(pieces, closes, open + 1, &local_name!("span"))?;
    if !has_content(&pieces[phrase.clone()], false) {
        return None;
    }
    let note = children_after_blank(pieces, closes, phrase.end + 1, &local_name!("div"))?;
    if !has_content(&pieces[note.clone()], true) {
        return None;
    }
    let close = skip_blank(pieces, note.end + 1);
    let is_closed =
        matches!(pieces.get(close), Some(Piece::Close(name)) if *name == local_name!("abbr"));
    is_closed.then_some(Annotation {
        open,
        phrase,
        note,
        close,
    })
}

fn children_after_blank(
    pieces: &[Piece],
    closes: &[Option<usize>],
    from: usize,
    name: &LocalName,
) -> Option<Range<usize>> {
    let open = skip_blank(pieces, from);
    if !is_open(pieces.get(open)?, name) {
        return None;
    }
    Some(open + 1..closes[open]?)
}

fn skip_blank(pieces: &[Piece], position: usize) -> usize {
    match pieces.get(position) {
        Some(Piece::Text(text)) if text.trim().is_empty() => position + 1,
        _ => position,
    }
}

fn is_open(piece: &Piece, name: &LocalName) -> bool {
    matches!(piece, Piece::Open(tag) if tag.name == *name)
}

fn has_content(children: &[Piece], counts_images: bool) -> bool {
    let mut found = false;
    for piece in children {
        match piece {
            Piece::Open(tag) if tag.name == local_name!("abbr") => return false,
            Piece::Close(name) if *name == local_name!("abbr") => return false,
            Piece::Open(tag) if tag.name == local_name!("img") => found |= counts_images,
            Piece::Text(text) => found |= !text.trim().is_empty(),
            _ => {}
        }
    }
    found
}

fn rewrite_body(pieces: &[Piece], annotations: &[Annotation], base: &Url) -> String {
    let mut body = Emitter::keeping_ids();
    let mut copied = 0;
    for (annotation, number) in annotations.iter().zip(1..) {
        let before = &pieces[copied..annotation.open];
        let phrase = &pieces[annotation.phrase.clone()];
        for piece in before.iter().chain(phrase) {
            body.piece(piece);
        }
        for piece in reference_pieces(base, number) {
            body.piece(&piece);
        }
        copied = annotation.close + 1;
    }
    for piece in &pieces[copied..] {
        body.piece(piece);
    }
    body.finish()
}

fn reference_pieces(base: &Url, number: usize) -> [Piece; 5] {
    let mut target = base.clone();
    target.set_fragment(Some(&note_id(number)));
    [
        generated_open("sup", &[]),
        generated_open("a", &[("href", target.as_str())]),
        Piece::Text(number.to_string()),
        generated_close("a"),
        generated_close("sup"),
    ]
}

fn render_note(children: &[Piece]) -> String {
    let mut note = Emitter::keeping_ids();
    for piece in children {
        match piece {
            Piece::Text(text) => write_with_breaks(&mut note, text),
            tag => note.piece(tag),
        }
    }
    note.finish()
}

fn write_with_breaks(emitter: &mut Emitter, text: &str) {
    let core = text.trim();
    if core.is_empty() {
        emitter.text(text);
        return;
    }
    let start = text.len() - text.trim_start().len();
    emitter.text(&text[..start]);
    for (index, line) in core.split('\n').enumerate() {
        if index > 0 {
            emitter.piece(&generated_open("br", &[]));
            emitter.piece(&generated_close("br"));
        }
        emitter.text(line);
    }
    emitter.text(&text[start + core.len()..]);
}
