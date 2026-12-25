use std::fmt::{self, Write};

const MAX_LABEL: usize = 63;
const MAX_WIRE: usize = 255;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Name(Box<[u8]>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameError {
    Empty,
    NoDot,
    NotAscii,
    BadLabel,
    TooLong,
}

impl Name {
    pub fn from_wire(uncompressed_with_root: &[u8]) -> Option<Name> {
        let bytes = uncompressed_with_root;
        if bytes.len() > MAX_WIRE {
            return None;
        }
        let mut at = 0;
        loop {
            let length = usize::from(*bytes.get(at)?);
            if length == 0 {
                break;
            }
            if length > MAX_LABEL {
                return None;
            }
            at += length + 1;
        }
        (at + 1 == bytes.len()).then(|| Name(bytes.to_ascii_lowercase().into()))
    }

    pub fn from_text(text: &str) -> Result<Name, NameError> {
        if !text.is_ascii() {
            return Err(NameError::NotAscii);
        }
        let text = text.strip_suffix('.').unwrap_or(text);
        if text.is_empty() {
            return Err(NameError::Empty);
        }
        if text.len() + 2 > MAX_WIRE {
            return Err(NameError::TooLong);
        }
        let mut wire = Vec::with_capacity(text.len() + 2);
        for label in text.split('.') {
            push_label(&mut wire, label)?;
        }
        wire.push(0);
        Ok(Name(wire.into()))
    }

    pub fn own_domain(typed: &str) -> Result<Name, NameError> {
        let typed = typed.trim();
        if !typed.is_ascii() {
            return Err(NameError::NotAscii);
        }
        let without_dot = typed.strip_suffix('.').unwrap_or(typed);
        if without_dot.is_empty() {
            return Err(NameError::Empty);
        }
        if !without_dot.contains('.') {
            return Err(NameError::NoDot);
        }
        Name::from_text(typed)
    }

    pub fn as_wire(&self) -> &[u8] {
        &self.0
    }

    pub fn self_and_parents(&self) -> impl Iterator<Item = &[u8]> {
        let mut rest: &[u8] = &self.0;
        std::iter::from_fn(move || {
            let length = usize::from(*rest.first()?);
            if length == 0 {
                return None;
            }
            let current = rest;
            rest = rest.get(length + 1..)?;
            Some(current)
        })
    }

    pub fn is_under(&self, parent: &Name) -> bool {
        let parent_is_root = parent.0.len() == 1;
        parent_is_root
            || self
                .self_and_parents()
                .any(|suffix| suffix == parent.as_wire())
    }
}

fn push_label(wire: &mut Vec<u8>, label: &str) -> Result<(), NameError> {
    let allowed = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_';
    if label.is_empty() || !label.bytes().all(allowed) {
        return Err(NameError::BadLabel);
    }
    if label.len() > MAX_LABEL {
        return Err(NameError::TooLong);
    }
    wire.push(label.len() as u8);
    wire.extend(label.bytes().map(|byte| byte.to_ascii_lowercase()));
    Ok(())
}

impl fmt::Display for Name {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        if self.0.len() == 1 {
            return formatter.write_char('.');
        }
        for (index, suffix) in self.self_and_parents().enumerate() {
            if index > 0 {
                formatter.write_char('.')?;
            }
            write_label(formatter, label_of(suffix))?;
        }
        Ok(())
    }
}

fn label_of(suffix: &[u8]) -> &[u8] {
    let length = suffix.first().map_or(0, |&length| usize::from(length));
    suffix.get(1..=length).unwrap_or_default()
}

fn write_label(formatter: &mut fmt::Formatter, label: &[u8]) -> fmt::Result {
    for &byte in label {
        if byte.is_ascii_graphic() && byte != b'.' && byte != b'\\' {
            formatter.write_char(char::from(byte))?;
        } else {
            write!(formatter, "\\{byte:03}")?;
        }
    }
    Ok(())
}
