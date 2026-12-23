//! Where the nodes of a template are in the file that holds it, in ngtsc's units.
//!
//! A span of the AST counts bytes of the template's text. ngtsc's spans, which it also writes into
//! the type-check blocks (`/*12,20*/`), count UTF-16 units of the *file*: for an inline template
//! they start at the literal in the `.ts` file and count its escapes as they are written.
//!
//! A position in an expression is a special case. Upstream computes it as the position of the
//! expression's text plus an index in that text, after the escapes are read. So behind an escape
//! *in the same text* it is too small: in `'{{ \'a\' + b }}'` the span of `b` is two units off.
//! The generated code has these spans, and so there are three methods, by the class of upstream's
//! span:
//!
//! | upstream                                                     | method                       |
//! | ------------------------------------------------------------ | ---------------------------- |
//! | `ParseSourceSpan`: `sourceSpan`, `keySpan`, ... of R3 nodes  | [`OffsetMap::span`]          |
//! | `AbsoluteSourceSpan`: `sourceSpan`, `nameSpan`, ... of `AST` | [`OffsetMap::absolute_span`] |
//! | `ParseSourceSpan` made by `moveParseSourceSpan` from the     | [`OffsetMap::moved_span`]    |
//! | second: `templateAttrs` and `variables` of `*directive`      |                              |
//!
//! Upstream keeps the value of a binding in an `ASTWithSource`, whose span is that of the text and
//! not that of the expression in it. The R3 AST of `oxc_angular_compiler` has no such node:
//! [`value_text_span`] has the same span, for [`OffsetMap::moved_span`].

use oxc_angular_compiler::ast::expression::AbsoluteSourceSpan;
use oxc_angular_compiler::ast::html::HtmlNode;
use oxc_angular_compiler::ast::r3::R3BoundAttribute;
use oxc_angular_compiler::component::cook_literal;
use oxc_span::Span;

/// Upstream's offset -1, for nodes of a host binding that are not in the source: both ends of a
/// span are this. The methods of [`OffsetMap`] leave it as it is. Print an offset with
/// `cast_signed`.
pub const NO_OFFSET: u32 = u32::MAX;

/// A range in a source file, in UTF-16 units.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SourceRange {
    /// The first unit.
    pub start: u32,
    /// The unit after the last.
    pub end: u32,
}

/// Maps the spans of one template's AST to ngtsc's spans.
#[derive(Clone, Debug, Default)]
pub struct OffsetMap {
    /// The offset of the template's text in the file.
    base: u32,
    /// `None` if the text is ASCII and is in the file as it is.
    table: Option<Box<Table>>,
}

#[derive(Clone, Debug)]
struct Table {
    /// The offset in the file, less `base`, of each byte of the text and of its end.
    offsets: Vec<u32>,
    /// The offset in the text of each byte and of the end, in UTF-16 units. Empty if the text has
    /// no escapes, because it is `offsets` then.
    units: Vec<u32>,
    /// Where the texts that hold expressions start, sorted.
    roots: Vec<u32>,
}

/// The span of the text that the value of a binding was parsed from (`value.sourceSpan` in
/// upstream, where `value` is an `ASTWithSource`). Without a value, it is empty.
pub fn value_text_span(attribute: &R3BoundAttribute<'_>) -> Span {
    attribute.value_span.unwrap_or_else(|| Span::empty(attribute.source_span.start))
}

/// The UTF-16 offset of each byte of `text` and of its end. A byte inside a character has the
/// offset of the character.
fn utf16_offsets(text: &str) -> Vec<u32> {
    let mut offsets = Vec::with_capacity(text.len() + 1);
    let mut offset = 0;
    for c in text.chars() {
        offsets.extend(std::iter::repeat_n(offset, c.len_utf8()));
        offset += if c.len_utf16() == 1 { 1 } else { 2 };
    }
    offsets.push(offset);
    offsets
}

impl OffsetMap {
    /// The map of a template that is in the file as it is: in a file of its own, or in a literal
    /// without escapes. `base` is where it starts, in UTF-16 units.
    pub fn new(text: &str, base: u32) -> Self {
        let table = (!text.is_ascii()).then(|| {
            let offsets = utf16_offsets(text);
            Box::new(Table { offsets, units: Vec::new(), roots: Vec::new() })
        });
        Self { base, table }
    }

    /// Reads the template of a string literal, and returns it with its map. The text has the line
    /// endings of the file, also from a literal with backquotes: parse it with
    /// `ParseTemplateOptions::preserve_line_endings`, as ngtsc does for type checking.
    ///
    /// `raw` is the text between the quotes as it is written and `base` where it starts in the
    /// file, in UTF-16 units. `None` for a text that is not valid JavaScript.
    ///
    /// If the template has escapes, the map needs [`add_expressions`](Self::add_expressions) too.
    pub fn of_literal(raw: &str, base: u32) -> Option<(String, Self)> {
        if !raw.contains('\\') {
            return Some((raw.to_owned(), Self::new(raw, base)));
        }
        let (text, bytes) = cook_literal(raw, 0, false)?;
        let raw_offsets = utf16_offsets(raw);
        let end = raw_offsets.last().copied();
        let offsets = bytes.iter().map(|&at| raw_offsets[at as usize]).chain(end).collect();
        let units = utf16_offsets(&text);
        let table = Some(Box::new(Table { offsets, units, roots: Vec::new() }));
        Some((text, Self { base, table }))
    }

    /// Finds the texts of the template that hold expressions, in the parsed HTML. Does nothing for
    /// a template without escapes.
    pub fn add_expressions(&mut self, nodes: &[HtmlNode<'_>]) {
        let Some(table) = &mut self.table else { return };
        if !table.units.is_empty() {
            collect_roots(nodes, &mut table.roots);
            table.roots.sort_unstable();
            table.roots.dedup();
        }
    }

    /// Maps a span of a node.
    pub fn span(&self, span: Span) -> SourceRange {
        let map = |at: u32| match &self.table {
            _ if at == NO_OFFSET => at,
            Some(table) => self.base + table.offset(at),
            None => self.base + at,
        };
        SourceRange { start: map(span.start), end: map(span.end) }
    }

    /// Maps a span of an expression.
    pub fn absolute_span(&self, span: AbsoluteSourceSpan) -> SourceRange {
        self.moved_span(span.to_span())
    }

    /// Maps a span of a node that upstream computes from the span of an expression.
    pub fn moved_span(&self, span: Span) -> SourceRange {
        let Some(table) = self.table.as_deref().filter(|table| !table.roots.is_empty()) else {
            return self.span(span);
        };
        let root = match table.roots.partition_point(|&root| root <= span.start) {
            0 => 0,
            after => table.roots[after - 1],
        };
        let start = self.base + table.offset(root) - table.unit(root);
        SourceRange { start: start + table.unit(span.start), end: start + table.unit(span.end) }
    }
}

impl Table {
    fn offset(&self, at: u32) -> u32 {
        self.offsets[(at as usize).min(self.offsets.len() - 1)]
    }

    fn unit(&self, at: u32) -> u32 {
        self.units[(at as usize).min(self.units.len() - 1)]
    }
}

/// Collects where the texts that upstream parses expressions from start.
fn collect_roots(nodes: &[HtmlNode<'_>], roots: &mut Vec<u32>) {
    for node in nodes {
        let (attributes, directives, children) = match node {
            HtmlNode::Text(text) => {
                roots.push(text.full_start.unwrap_or(text.span.start));
                continue;
            }
            HtmlNode::LetDeclaration(node) => {
                roots.push(node.value_span.start);
                continue;
            }
            HtmlNode::Expansion(node) => {
                roots.push(node.switch_value_span.start);
                for case in &node.cases {
                    collect_roots(&case.expansion, roots);
                }
                continue;
            }
            HtmlNode::Block(node) => {
                roots.extend(node.parameters.iter().map(|parameter| parameter.span.start));
                collect_roots(&node.children, roots);
                continue;
            }
            HtmlNode::Element(node) => (&node.attrs, &node.directives, &node.children),
            HtmlNode::Component(node) => (&node.attrs, &node.directives, &node.children),
            HtmlNode::Attribute(_)
            | HtmlNode::Comment(_)
            | HtmlNode::ExpansionCase(_)
            | HtmlNode::BlockParameter(_) => continue,
        };
        for attribute in attributes.iter().chain(directives.iter().flat_map(|node| &node.attrs)) {
            // The name of a `*directive` is parsed like its value.
            roots.push(attribute.span.start);
            roots.extend(attribute.value_span.map(|span| span.start));
        }
        collect_roots(children, roots);
    }
}
