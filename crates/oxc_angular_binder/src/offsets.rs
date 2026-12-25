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
//! [`OffsetMap::value_text_span`] has the same span.

use oxc_angular_compiler::ast::expression::{AbsoluteSourceSpan, BindingType};
use oxc_angular_compiler::ast::html::{HtmlAttribute, HtmlNode, InterpolatedTokenType};
use oxc_angular_compiler::ast::r3::R3BoundAttribute;
use oxc_angular_compiler::component::cook_literal;
use oxc_angular_compiler::encode_utf16;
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
    /// Whether the text can have an HTML entity.
    has_entities: bool,
    /// The spans of the values of attributes with an HTML entity, sorted, and their lengths in
    /// UTF-16 units after the entities are read.
    decoded_values: Vec<(Span, u32)>,
}

#[derive(Clone, Debug)]
struct Table {
    /// The offset in the file, less `base`, of each byte of the text and of its end.
    offsets: Vec<u32>,
    /// The offset in the text of each byte and of the end, in UTF-16 units. Empty if the text has
    /// no escapes, because it is `offsets` then.
    units: Vec<u32>,
    /// The texts that hold expressions, sorted.
    roots: Vec<Root>,
    /// Where the attributes start, sorted.
    attributes: Vec<u32>,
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
            Box::new(Table {
                offsets,
                units: Vec::new(),
                roots: Vec::new(),
                attributes: Vec::new(),
            })
        });
        Self { base, table, has_entities: text.contains('&'), decoded_values: Vec::new() }
    }

    /// Reads the template of a string literal, and returns it with its map. The text has the line
    /// endings of the file, also from a literal with backquotes: parse it with
    /// `ParseTemplateOptions::preserve_line_endings`, as ngtsc does for type checking.
    ///
    /// `raw` is the text between the quotes as it is written and `base` where it starts in the
    /// file, in UTF-16 units. `None` for a text that is not valid JavaScript.
    pub fn of_literal(raw: &str, base: u32) -> Option<(String, Self)> {
        if !raw.contains('\\') {
            return Some((raw.to_owned(), Self::new(raw, base)));
        }
        let (text, bytes) = cook_literal(raw, 0, false)?;
        let raw_offsets = utf16_offsets(raw);
        let end = raw_offsets.last().copied();
        let offsets = bytes.iter().map(|&at| raw_offsets[at as usize]).chain(end).collect();
        let units = utf16_offsets(&text);
        let table =
            Some(Box::new(Table { offsets, units, roots: Vec::new(), attributes: Vec::new() }));
        let has_entities = text.contains('&');
        Some((text, Self { base, table, has_entities, decoded_values: Vec::new() }))
    }

    /// Finds the texts of the template that hold expressions, in the parsed HTML. Every map needs
    /// this before it is used. It does nothing for a template without escapes and HTML entities.
    pub fn add_expressions(&mut self, nodes: &[HtmlNode<'_>]) {
        let table = self.table.as_deref_mut().filter(|table| !table.units.is_empty());
        if table.is_none() && !self.has_entities {
            return;
        }
        let mut texts = Texts::default();
        texts.collect(nodes, false);
        if let Some(table) = table {
            texts.roots.sort_unstable();
            table.roots = texts.roots;
            texts.attributes.sort_unstable();
            table.attributes = texts.attributes;
        }
        texts.decoded_values.sort_unstable_by_key(|&(span, _)| (span.start, span.end));
        self.decoded_values = texts.decoded_values;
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
        // No expression ends where the template starts. Upstream has the offset 0 *of the file* for
        // the missing expression of `@switch ()`.
        if span.end == 0 {
            return SourceRange { start: 0, end: 0 };
        }
        let Some(table) = self.table_of_expressions() else { return self.span(span.to_span()) };
        let root = table.root(span.start);
        SourceRange {
            start: self.base + table.moved(root, span.start),
            end: self.base + table.moved(root, span.end),
        }
    }

    /// Maps a span of a node that upstream computes from the span of an expression, and also the
    /// span of a `let-` attribute.
    pub fn moved_span(&self, span: Span) -> SourceRange {
        let Some(table) = self.table_of_expressions() else { return self.span(span) };
        // No binding of a `*directive` starts at the star.
        if table.attributes.binary_search(&span.start).is_ok() {
            return self.span(span);
        }
        // The first binding of a `*directive` starts in its name and ends in its value.
        SourceRange {
            start: self.base + table.moved(table.root(span.start), span.start),
            end: self.base + table.moved(table.root(span.end), span.end),
        }
    }

    /// The table, if a position in an expression can be another than that in the file.
    fn table_of_expressions(&self) -> Option<&Table> {
        self.table.as_deref().filter(|table| !table.roots.is_empty())
    }

    /// The span of the text that the value of a binding was parsed from (`value.sourceSpan` in
    /// upstream, where `value` is an `ASTWithSource`). Without a value, it is empty.
    ///
    /// Upstream adds the length of the text to its start. It has read the HTML entities by then, so
    /// the span ends too early after an entity.
    pub fn value_text_span(&self, attribute: &R3BoundAttribute<'_>) -> SourceRange {
        let span = attribute.value_span.unwrap_or_else(|| Span::empty(attribute.source_span.start));
        let mut range = self.moved_span(span);
        // Upstream parses the text `undefined` for `[@trigger]` without a value.
        if attribute.binding_type == BindingType::LegacyAnimation && range.start == range.end {
            range.end = range.start + 9;
            return range;
        }
        // The span of a part of a `*directive` has that length already.
        let key = (span.start, span.end);
        let found = self.decoded_values.binary_search_by_key(&key, |(it, _)| (it.start, it.end));
        if let Ok(at) = found {
            range.end = range.start + self.decoded_values[at].1;
        }
        range
    }
}

impl Table {
    fn offset(&self, at: u32) -> u32 {
        self.offsets[(at as usize).min(self.offsets.len() - 1)]
    }

    fn unit(&self, at: u32) -> u32 {
        self.units[(at as usize).min(self.units.len() - 1)]
    }

    /// Where the text starts that a position is in.
    fn root(&self, at: u32) -> u32 {
        match self.roots.partition_point(|root| root.first <= at) {
            0 => 0,
            after => self.roots[after - 1].start,
        }
    }

    /// The offset of a position as upstream computes it: that of the text's start plus the index
    /// in the text.
    fn moved(&self, root: u32, at: u32) -> u32 {
        self.offset(root) + self.unit(at) - self.unit(root)
    }
}

/// A text that upstream parses expressions from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Root {
    /// The first position that upstream has in it. For an error (see `Parser::is_past_end`) that
    /// is one before an expression, which can start where the text does. In another text it cannot,
    /// and the position before it can be one after the end of the text before: that is where
    /// upstream has the error of an escape character at the end.
    first: u32,
    start: u32,
}

/// The texts that upstream parses expressions from.
#[derive(Default)]
struct Texts {
    roots: Vec<Root>,
    /// Where the attributes start.
    attributes: Vec<u32>,
    /// See [`OffsetMap::decoded_values`].
    decoded_values: Vec<(Span, u32)>,
}

impl Texts {
    /// Adds a text that starts with an expression.
    fn expression(&mut self, start: u32) {
        self.roots.push(Root { first: start.saturating_sub(1), start });
    }

    /// Adds a text with something before its first expression.
    fn text(&mut self, start: u32) {
        self.roots.push(Root { first: start, start });
    }

    fn collect(&mut self, nodes: &[HtmlNode<'_>], is_in_icu: bool) {
        for node in nodes {
            let (attributes, directives, children) = match node {
                HtmlNode::Text(text) => {
                    self.text(text.full_start.unwrap_or(text.span.start));
                    if is_in_icu {
                        // Each interpolation is a placeholder, with a text of its own.
                        let interpolations = text.tokens.iter().filter(|token| {
                            token.token_type == InterpolatedTokenType::Interpolation
                        });
                        interpolations.for_each(|token| self.text(token.span.start));
                    }
                    continue;
                }
                HtmlNode::LetDeclaration(node) => {
                    self.expression(node.value_span.start);
                    continue;
                }
                HtmlNode::Expansion(node) => {
                    self.expression(node.switch_value_span.start);
                    for case in &node.cases {
                        self.collect(&case.expansion, true);
                    }
                    continue;
                }
                HtmlNode::Block(node) => {
                    let mut parameters = node.parameters.iter().map(|it| it.span.start);
                    if let Some(first) = parameters.next() {
                        self.expression(first);
                    }
                    // The others start with a keyword.
                    parameters.for_each(|start| self.text(start));
                    self.collect(&node.children, is_in_icu);
                    continue;
                }
                HtmlNode::Element(node) => (&node.attrs, &node.directives, &node.children),
                HtmlNode::Component(node) => (&node.attrs, &node.directives, &node.children),
                HtmlNode::Attribute(_)
                | HtmlNode::Comment(_)
                | HtmlNode::ExpansionCase(_)
                | HtmlNode::BlockParameter(_) => continue,
            };
            let directives = directives.iter().flat_map(|node| &node.attrs);
            for attribute in attributes.iter().chain(directives) {
                self.attribute(attribute);
            }
            self.collect(children, is_in_icu);
        }
    }

    fn attribute(&mut self, attribute: &HtmlAttribute<'_>) {
        // The name of a `*directive` is parsed like its value.
        self.text(attribute.span.start);
        self.attributes.push(attribute.span.start);
        let Some(span) = attribute.value_span else { return };
        self.expression(span.start);
        // An entity can be as many bytes as its character, but not if that is ASCII.
        if attribute.value.len() != span.size() as usize || !attribute.value.is_ascii() {
            let length = encode_utf16(&attribute.value).count();
            self.decoded_values.push((span, u32::try_from(length).unwrap_or(u32::MAX)));
        }
    }
}
