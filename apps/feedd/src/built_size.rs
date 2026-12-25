use crate::net::FEED_LIMIT;
use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::tree_builder::{ElementFlags, NodeOrText, QuirksMode, TreeBuilderOpts, TreeSink};
use html5ever::{Attribute, ExpandedName, ParseOpts, QualName, local_name, ns, parse_document};
use std::borrow::Cow;
use std::cell::Cell;
use std::rc::Rc;

const PIECE: usize = 4096;

pub fn exceeds(html: &str, limit: usize) -> bool {
    let options = ParseOpts {
        tree_builder: TreeBuilderOpts {
            scripting_enabled: false,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut parser = parse_document(Counter::new(limit), options);
    let mut rest = html;
    while !rest.is_empty() {
        let (piece, after) = rest.split_at(rest.floor_char_boundary(PIECE));
        parser.process(StrTendril::from_slice(piece));
        if parser.tokenizer.sink.sink.is_over() {
            return true;
        }
        rest = after;
    }
    parser.finish()
}

struct Element {
    name: QualName,
    holds_html: bool,
}

struct Counter {
    limit: usize,
    built: Cell<usize>,
    attribute_bytes: Cell<u64>,
}

impl Counter {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            built: Cell::new(0),
            attribute_bytes: Cell::new(0),
        }
    }

    fn is_over(&self) -> bool {
        self.built.get() > self.limit || self.attribute_bytes.get() > FEED_LIMIT
    }

    fn count_attributes(&self, attrs: &[Attribute]) {
        let bytes: usize = attrs
            .iter()
            .map(|attr| attr.name.local.len() + attr.value.len())
            .sum();
        self.built.set(self.built.get() + attrs.len());
        self.attribute_bytes
            .set(self.attribute_bytes.get() + bytes as u64);
    }

    fn unnamed() -> Rc<Element> {
        Rc::new(Element {
            name: QualName::new(None, ns!(), local_name!("")),
            holds_html: false,
        })
    }
}

impl TreeSink for Counter {
    type Handle = Rc<Element>;
    type Output = bool;
    type ElemName<'a> = ExpandedName<'a>;

    fn finish(self) -> bool {
        self.is_over()
    }

    fn create_element(
        &self,
        name: QualName,
        attrs: Vec<Attribute>,
        flags: ElementFlags,
    ) -> Self::Handle {
        self.built.set(self.built.get() + 1);
        self.count_attributes(&attrs);
        Rc::new(Element {
            name,
            holds_html: flags.mathml_annotation_xml_integration_point,
        })
    }

    fn elem_name<'a>(&'a self, target: &'a Self::Handle) -> ExpandedName<'a> {
        target.name.expanded()
    }

    fn is_mathml_annotation_xml_integration_point(&self, handle: &Self::Handle) -> bool {
        handle.holds_html
    }

    fn get_document(&self) -> Self::Handle {
        Self::unnamed()
    }

    fn get_template_contents(&self, _: &Self::Handle) -> Self::Handle {
        Self::unnamed()
    }

    fn create_comment(&self, _: StrTendril) -> Self::Handle {
        Self::unnamed()
    }

    fn create_pi(&self, _: StrTendril, _: StrTendril) -> Self::Handle {
        Self::unnamed()
    }

    fn same_node(&self, x: &Self::Handle, y: &Self::Handle) -> bool {
        Rc::ptr_eq(x, y)
    }

    fn parse_error(&self, _: Cow<'static, str>) {}

    fn set_quirks_mode(&self, _: QuirksMode) {}

    fn append(&self, _: &Self::Handle, _: NodeOrText<Self::Handle>) {}

    fn append_based_on_parent_node(
        &self,
        _: &Self::Handle,
        _: &Self::Handle,
        _: NodeOrText<Self::Handle>,
    ) {
    }

    fn append_before_sibling(&self, _: &Self::Handle, _: NodeOrText<Self::Handle>) {}

    fn append_doctype_to_document(&self, _: StrTendril, _: StrTendril, _: StrTendril) {}

    fn add_attrs_if_missing(&self, _: &Self::Handle, attrs: Vec<Attribute>) {
        self.count_attributes(&attrs);
    }

    fn remove_from_parent(&self, _: &Self::Handle) {}

    fn reparent_children(&self, _: &Self::Handle, _: &Self::Handle) {}
}
