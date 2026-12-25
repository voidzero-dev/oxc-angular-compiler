//! HTML template parser.
//!
//! Parses Angular HTML templates from tokens.
//!
//! Ported from Angular's `ml_parser/parser.ts`.

use std::sync::Arc;

use oxc_allocator::{Allocator, Box, FromIn, Vec};
use oxc_span::Span;
use oxc_str::Ident;
use rustc_hash::FxHashMap;

use crate::ast::html::{
    BlockType, HtmlAttribute, HtmlBlock, HtmlBlockParameter, HtmlComment, HtmlDirective,
    HtmlElement, HtmlExpansion, HtmlExpansionCase, HtmlLetDeclaration, HtmlNode,
    HtmlStartTagComment, HtmlText, InterpolatedToken, InterpolatedTokenType,
};
use crate::parser::expression::BindingParser;
use crate::parser::{MAX_CALL_STACK_ERROR, TemplateSyntax, depth_limit_reached, depth_limits};
use crate::transform::control_flow::is_else_if_pattern;
use crate::util::lone_surrogate::push_joined;
use crate::util::{ParseError, ParseLocation, ParseSourceFile, ParseSourceSpan};

use super::entities::decode_entities_in_string;
use super::lexer::{HtmlLexer, HtmlToken, HtmlTokenType};
use super::tags::{
    HtmlTagDefinition, get_html_tag_definition, is_void_element, merge_ns_and_name, split_ns_name,
    tag_definition,
};

/// Result of parsing an HTML template.
pub struct HtmlParseResult<'a> {
    /// The root nodes.
    pub nodes: Vec<'a, HtmlNode<'a>>,
    /// Parsing errors.
    pub errors: std::vec::Vec<ParseError>,
}

/// Index into the container stack, pointing to a Block or Element.
#[derive(Debug, Clone, Copy)]
enum ContainerIndex {
    /// Index of a Block node.
    Block(usize),
    /// Index of an Element node.
    Element(usize),
}

/// What the tree builder reads of an open element, besides its node.
struct OpenElement<'a> {
    /// The namespace it passes down to the tags inside it, unless its name stops that
    /// (`foreignObject`).
    passes_down: Option<&'a str>,
    /// The tag definition of its full name. A selectorless component has that of its host tag,
    /// or none.
    definition: Option<HtmlTagDefinition>,
}

/// HTML template parser.
pub struct HtmlParser<'a> {
    /// The allocator.
    allocator: &'a Allocator,
    /// The source file for error reporting.
    source_file: Arc<ParseSourceFile>,
    /// The syntax to read.
    syntax: TemplateSyntax,
    /// The tokens.
    tokens: std::vec::Vec<HtmlToken>,
    /// Current token index.
    index: usize,
    /// Parsing errors.
    errors: std::vec::Vec<ParseError>,
    /// Root nodes (nodes not inside any container).
    root_nodes: std::vec::Vec<HtmlNode<'a>>,
    /// All Block nodes created during parsing (for container stack).
    blocks: std::vec::Vec<HtmlBlock<'a>>,
    /// All Element nodes created during parsing (for container stack).
    elements: std::vec::Vec<HtmlElement<'a>>,
    /// Stack of containers (Blocks and Elements) for parent-child tracking.
    container_stack: std::vec::Vec<ContainerIndex>,
    /// For each `ExpansionCaseExpStart` token index checked so far, the index of its
    /// matching `ExpansionCaseExpEnd` (see [`Self::collect_expansion_case`]).
    case_ends: FxHashMap<usize, usize>,
    /// For each entry of `elements`, what the tree builder reads of it while it is open.
    open_elements: std::vec::Vec<OpenElement<'a>>,
    /// For each entry of `blocks`, the namespace the open elements around it pass
    /// down (a block passes it on as it is).
    block_ns: std::vec::Vec<Option<&'a str>>,
    /// How deep the containers set aside by the ICU cases being parsed nest, with
    /// those ICUs and cases: the depth `container_stack` starts at.
    outer_depth: usize,
    /// How deep a template may nest: `MAX_TEMPLATE_DEPTH`, or the lower limit of
    /// `with_depth_limits`.
    max_depth: usize,
    /// The offset of the first node nested deeper than `max_depth`. The parse then
    /// reports `MAX_CALL_STACK_ERROR` there, unless it has other errors.
    too_deep: Option<u32>,
    /// How many ICUs are being parsed: they are parsed recursively.
    icu_depth: usize,
    /// When ICUs nest deeper than `max_depth`, the rest of the input is skipped:
    /// how many errors were found before. The errors of the cut parse are dropped.
    errors_before_skip: Option<usize>,
}

impl<'a> HtmlParser<'a> {
    /// Creates a new parser.
    pub fn new(allocator: &'a Allocator, source: &'a str, url: &str) -> Self {
        Self::new_internal(
            allocator,
            source,
            url,
            false,
            false,
            None,
            true,
            true,
            TemplateSyntax::LATEST,
            None,
            false,
            false,
        )
    }

    /// Creates a new parser with selectorless mode enabled.
    pub fn with_selectorless(allocator: &'a Allocator, source: &'a str, url: &str) -> Self {
        Self::new_internal(
            allocator,
            source,
            url,
            true,
            false,
            None,
            true,
            true,
            TemplateSyntax::LATEST,
            None,
            false,
            false,
        )
    }

    /// Creates a new parser with expansion forms (ICU messages) enabled.
    pub fn with_expansion_forms(allocator: &'a Allocator, source: &'a str, url: &str) -> Self {
        Self::new_internal(
            allocator,
            source,
            url,
            false,
            true,
            None,
            true,
            true,
            TemplateSyntax::LATEST,
            None,
            false,
            false,
        )
    }

    /// Creates a new parser with expansion forms and leading trivia chars enabled.
    pub fn with_expansion_forms_and_trivia(
        allocator: &'a Allocator,
        source: &'a str,
        url: &str,
        leading_trivia_chars: std::vec::Vec<char>,
    ) -> Self {
        Self::new_internal(
            &allocator,
            source,
            url,
            false,
            true,
            Some(leading_trivia_chars),
            true,
            true,
            TemplateSyntax::LATEST,
            None,
            false,
            false,
        )
    }

    /// Creates a new parser with the given template options.
    ///
    /// This is the recommended way to create a parser as it allows
    /// full control over parsing behavior.
    pub fn with_options(
        allocator: &'a Allocator,
        source: &'a str,
        url: &str,
        options: &super::super::ParseTemplateOptions,
    ) -> Self {
        Self::new_internal(
            &allocator,
            source,
            url,
            options.enable_selectorless,
            options.tokenize_expansion_forms,
            options.leading_trivia_chars.clone(),
            options.enable_block_syntax,
            options.enable_let_syntax,
            options.syntax,
            options.interpolation.as_ref().map(|(s, e)| (s.as_str(), e.as_str())),
            options.preserve_line_endings,
            options.i18n_normalize_line_endings_in_icus,
        )
    }

    /// Internal constructor.
    fn new_internal(
        allocator: &'a Allocator,
        source: &'a str,
        url: &str,
        selectorless: bool,
        expansion_forms: bool,
        leading_trivia_chars: Option<std::vec::Vec<char>>,
        tokenize_blocks: bool,
        tokenize_let: bool,
        syntax: TemplateSyntax,
        interpolation: Option<(&str, &str)>,
        preserve_line_endings: bool,
        normalize_icu_line_endings: bool,
    ) -> Self {
        let mut lexer = HtmlLexer::new(source)
            .with_preserved_line_endings(preserve_line_endings)
            .with_normalized_icu_line_endings(normalize_icu_line_endings)
            .with_selectorless(selectorless)
            .with_expansion_forms(expansion_forms)
            .with_blocks(tokenize_blocks)
            .with_let(tokenize_let)
            .with_syntax(syntax);

        if let Some(chars) = leading_trivia_chars {
            lexer = lexer.with_leading_trivia_chars(chars);
        }

        if let Some((start, end)) = interpolation {
            lexer = lexer.with_interpolation(start, end);
        }

        let result = lexer.tokenize();
        let source_file = Arc::new(ParseSourceFile::new(source.to_string(), url.to_string()));

        // Convert lexer errors to ParseErrors. `lex_err.position` is a
        // (line, column) pair; the span needs the byte offset.
        let mut errors = std::vec::Vec::new();
        for lex_err in result.errors {
            let loc = ParseLocation::new(
                source_file.clone(),
                lex_err.offset,
                lex_err.position.0,
                lex_err.position.1,
            );
            let end =
                ParseLocation::new(Arc::clone(&source_file), lex_err.end.max(lex_err.offset), 0, 0);
            let span = ParseSourceSpan::new(loc, end);
            errors.push(ParseError::new(span, lex_err.msg));
        }

        Self {
            allocator,
            source_file,
            syntax,
            tokens: result.tokens,
            index: 0,
            errors,
            root_nodes: std::vec::Vec::new(),
            blocks: std::vec::Vec::new(),
            elements: std::vec::Vec::new(),
            container_stack: std::vec::Vec::new(),
            case_ends: FxHashMap::default(),
            open_elements: std::vec::Vec::new(),
            block_ns: std::vec::Vec::new(),
            outer_depth: 0,
            max_depth: depth_limits().template,
            too_deep: None,
            icu_depth: 0,
            errors_before_skip: None,
        }
    }

    /// Records a node starting at `offset` that opens in the current container
    /// nested deeper than `max_depth`. The parse goes on (open elements and blocks
    /// are kept in a list, not on the call stack), so that the rest of the input is
    /// checked for errors too.
    fn check_depth(&mut self, offset: u32) {
        if self.outer_depth + self.container_stack.len() >= self.max_depth {
            self.too_deep.get_or_insert(offset);
        }
    }

    /// Creates a ParseError at the given offset with the given message.
    fn make_error(&self, offset: u32, msg: impl Into<String>) -> ParseError {
        self.make_span_error(offset, offset, msg)
    }

    /// Creates a ParseError over `start..end` with the given message.
    fn make_span_error(&self, start: u32, end: u32, msg: impl Into<String>) -> ParseError {
        let start_loc = ParseLocation::new(Arc::clone(&self.source_file), start, 0, 0);
        let end_loc = ParseLocation::new(Arc::clone(&self.source_file), end.max(start), 0, 0);
        ParseError::new(ParseSourceSpan::new(start_loc, end_loc), msg)
    }

    /// The `Unclosed block "name"` error Angular reports on a block left open, over
    /// the block's start (`@if (a) {`).
    fn unclosed_block_error(&self, block: &HtmlBlock<'a>) -> ParseError {
        self.make_span_error(
            block.start_span.start,
            block.start_span.end,
            format!("Unclosed block \"{}\"", block.name),
        )
    }

    /// Parses the template.
    pub fn parse(mut self) -> HtmlParseResult<'a> {
        // Parse all nodes using container stack
        while !self.at_end() {
            self.parse_and_add_node();
        }

        // Close all remaining containers at EOF (error recovery)
        // This ensures we still produce AST nodes even for unclosed elements.
        // Angular reports the blocks left open outermost first, as it walks
        // `_containerStack` front to back.
        for container in &self.container_stack {
            if let ContainerIndex::Block(idx) = *container {
                let err = self.unclosed_block_error(&self.blocks[idx]);
                self.errors.push(err);
            }
        }
        while let Some(container) = self.container_stack.pop() {
            match container {
                ContainerIndex::Block(idx) => {
                    // Convert block to node and add to parent
                    let block = self.take_block(idx);
                    let node = HtmlNode::Block(Box::new_in(block, &self.allocator));
                    self.add_to_parent(node);
                }
                ContainerIndex::Element(idx) => {
                    // Angular's parser is lenient and doesn't report errors for unclosed elements.
                    // The browser's HTML parser auto-closes elements, and Angular follows this behavior.
                    // We still recover by creating AST nodes for unclosed elements (below).

                    // Convert element to node and add to parent
                    let element = self.take_element(idx);
                    let node = HtmlNode::Element(Box::new_in(element, &self.allocator));
                    self.add_to_parent(node);
                }
            }
        }

        if let Some(count) = self.errors_before_skip {
            self.errors.truncate(count);
        }
        // Angular's tree builder keeps its open elements and blocks in a list too, and
        // its stack overflows on a deep template only in a visitor after the parse,
        // which runs only if the parse has no errors.
        if let Some(offset) = self.too_deep {
            // The result depends on `max_depth` only then: with other errors (all
            // of them found), nothing compiles the deep template.
            if self.errors.is_empty() || self.errors_before_skip.is_some() {
                depth_limit_reached();
            }
            if self.errors.is_empty() {
                self.errors.push(self.make_error(offset, MAX_CALL_STACK_ERROR));
            }
        }

        // Convert root_nodes to arena-allocated Vec
        let mut nodes = Vec::new_in(&self.allocator);
        for node in self.root_nodes {
            nodes.push(node);
        }

        HtmlParseResult { nodes, errors: self.errors }
    }

    // ========================================================================
    // Container stack management (ported from Angular's _TreeBuilder)
    // ========================================================================

    /// Adds a node to the current container (or root if no container).
    fn add_to_parent(&mut self, node: HtmlNode<'a>) {
        if let Some(container) = self.container_stack.last().copied() {
            match container {
                ContainerIndex::Block(idx) => {
                    self.blocks[idx].children.push(node);
                }
                ContainerIndex::Element(idx) => {
                    self.elements[idx].children.push(node);
                }
            }
        } else {
            self.root_nodes.push(node);
        }
    }

    /// Pushes a block onto the container stack.
    fn push_block_container(&mut self, block: HtmlBlock<'a>) {
        self.check_depth(block.span.start);
        let idx = self.blocks.len();
        self.block_ns.push(self.inherited_prefix());
        self.blocks.push(block);
        self.container_stack.push(ContainerIndex::Block(idx));
    }

    /// Pushes an element onto the container stack.
    ///
    /// As in Angular, that includes a void element, which the next text, comment,
    /// block or tag closes (see [`Self::close_void_element`]).
    fn push_element_container(&mut self, element: HtmlElement<'a>, open: OpenElement<'a>) {
        if !element.is_void {
            self.check_depth(element.span.start);
        }
        let idx = self.elements.len();
        self.elements.push(element);
        self.open_elements.push(open);
        self.container_stack.push(ContainerIndex::Element(idx));
    }

    /// Takes the element at `elements[idx]` out, to add it to its parent.
    fn take_element(&mut self, idx: usize) -> HtmlElement<'a> {
        std::mem::replace(
            &mut self.elements[idx],
            HtmlElement {
                name: Ident::from(""),
                namespace: None,
                component_prefix: None,
                component_tag_name: None,
                is_component: false,
                attrs: Vec::new_in(&self.allocator),
                directives: Vec::new_in(&self.allocator),
                comments: Vec::new_in(&self.allocator),
                children: Vec::new_in(&self.allocator),
                span: Span::new(0, 0),
                start_span: Span::new(0, 0),
                end_span: None,
                is_self_closing: false,
                is_void: false,
            },
        )
    }

    /// Takes the block at `blocks[idx]` out, to add it to its parent.
    fn take_block(&mut self, idx: usize) -> HtmlBlock<'a> {
        std::mem::replace(
            &mut self.blocks[idx],
            HtmlBlock {
                block_type: BlockType::If,
                name: Ident::from(""),
                parameters: Vec::new_in(&self.allocator),
                children: Vec::new_in(&self.allocator),
                span: Span::new(0, 0),
                name_span: Span::new(0, 0),
                start_span: Span::new(0, 0),
                end_span: None,
            },
        )
    }

    /// The namespace a tag without a prefix takes from the element it is in, as Angular's
    /// `_getPrefix`: `<area>` in `<svg>` is `:svg:area`.
    ///
    /// Each container stores what it passes down when it is pushed, so this reads the innermost
    /// one only (Angular's `_getClosestElementLikeParent` skips the blocks, which pass the
    /// namespace on as it is).
    fn inherited_prefix(&self) -> Option<&'a str> {
        match *self.container_stack.last()? {
            ContainerIndex::Element(idx) => self.open_elements[idx].passes_down,
            ContainerIndex::Block(idx) => self.block_ns[idx],
        }
    }

    /// The innermost container, if it is an element: its index in `elements`.
    fn top_element(&self) -> Option<usize> {
        match *self.container_stack.last()? {
            ContainerIndex::Element(idx) => Some(idx),
            ContainerIndex::Block(_) => None,
        }
    }

    /// Closes the innermost container, an element without an end tag.
    fn pop_top_element(&mut self, idx: usize) {
        self.container_stack.pop();
        let element = self.take_element(idx);
        self.add_to_parent(HtmlNode::Element(Box::new_in(element, &self.allocator)));
    }

    /// Angular's `_closeVoidElement`: text, a comment, CDATA, a block or a `@let` closes the void
    /// element before it. An ICU does not, so that it becomes a child of the void element.
    fn close_void_element(&mut self) {
        if let Some(idx) = self.top_element()
            && self.open_elements[idx].definition.as_ref().is_some_and(|def| def.is_void)
        {
            self.pop_top_element(idx);
        }
    }

    /// Closes the innermost element when a start tag has an implied end tag for it, as Angular's
    /// `_pushContainer`: one element only, even if the next one could be closed too. `namespace`
    /// and `local_name` make the full name of the tag (`:svg:p`); no tag definition lists a name
    /// with a namespace, but any name closes a void element.
    fn close_parent_by_child(&mut self, namespace: Option<&str>, local_name: &str) {
        if let Some(idx) = self.top_element()
            && let Some(def) = &self.open_elements[idx].definition
            && (def.is_void || (namespace.is_none() && def.is_closed_by_child(local_name)))
        {
            self.pop_top_element(idx);
        }
    }

    /// Pops the innermost block from the container stack and returns it as an
    /// HtmlNode, with whether an element above it needed an explicit end tag. As
    /// Angular's `_popContainer`, the elements above it are closed first.
    fn pop_block_container(&mut self, end_span: Option<Span>) -> (Option<HtmlNode<'a>>, bool) {
        // Find the topmost block in the stack
        for i in (0..self.container_stack.len()).rev() {
            if let ContainerIndex::Block(idx) = self.container_stack[i] {
                let unexpected_close = self.close_containers_above(i);
                // Remove from stack
                self.container_stack.pop();
                // Get the block and update its end span
                let mut block = self.take_block(idx);
                if let Some(es) = end_span {
                    block.end_span = Some(es);
                    block.span = Span::new(block.span.start, es.end);
                }
                return (
                    Some(HtmlNode::Block(Box::new_in(block, &self.allocator))),
                    unexpected_close,
                );
            }
        }
        (None, false)
    }

    /// Implicitly closes the containers above `container_stack[stack_idx]`, innermost
    /// first, adding each to its parent. Returns whether one of them needed an explicit
    /// end (an element whose end tag is not optional, or a block), which Angular's
    /// `_popContainer` reports as an unexpected close.
    fn close_containers_above(&mut self, stack_idx: usize) -> bool {
        let mut unexpected_close_detected = false;

        // Implicitly close all containers above the matching one (in reverse order)
        while self.container_stack.len() > stack_idx + 1 {
            let Some(container) = self.container_stack.pop() else {
                break; // Should not happen, but handle gracefully
            };
            match container {
                ContainerIndex::Element(idx) => {
                    // Only elements whose end tag is truly optional (closed_by_parent) may
                    // be implicitly closed silently. Anything else means this end tag is
                    // jumping past a still-open element, which is what Angular's reference
                    // parser flags via `unexpectedCloseTagDetected`.
                    let definition = &self.open_elements[idx].definition;
                    if !definition.as_ref().is_some_and(|def| def.closed_by_parent) {
                        unexpected_close_detected = true;
                    }
                    // Get the element without end_span (implicitly closed)
                    let element = self.take_element(idx);
                    // Add to the next parent on the stack (which is now the matching element)
                    self.add_to_parent(HtmlNode::Element(Box::new_in(element, &self.allocator)));
                }
                ContainerIndex::Block(idx) => {
                    // Blocks are never implicitly closed by a parent end tag.
                    unexpected_close_detected = true;
                    // Close blocks too (implicitly)
                    let block = self.take_block(idx);
                    self.add_to_parent(HtmlNode::Block(Box::new_in(block, &self.allocator)));
                }
            }
        }

        unexpected_close_detected
    }

    /// Closes the innermost open element that `is_match` accepts, at the end tag `end_span`.
    /// If there are unclosed elements above the matching one, they are implicitly closed first.
    ///
    /// Mirrors Angular's `_popContainer`: returns false if no element matches, or if an
    /// implicitly-closed container above the matching one required an explicit end tag
    /// (i.e. its tag definition does not have `closed_by_parent`, or it was a block). Both are
    /// an "Unexpected closing tag" diagnostic on the closing tag itself.
    fn pop_element_container(
        &mut self,
        is_match: impl Fn(&HtmlElement<'a>) -> bool,
        end_span: Span,
    ) -> bool {
        // Find the matching element in the stack and its element index
        let found =
            self.container_stack.iter().enumerate().rev().find_map(
                |(i, container)| match *container {
                    ContainerIndex::Element(idx) if is_match(&self.elements[idx]) => Some((i, idx)),
                    _ => None,
                },
            );
        let Some((match_stack_idx, match_elem_idx)) = found else {
            return false;
        };

        let unexpected_close_detected = self.close_containers_above(match_stack_idx);

        // Now pop the matching element from the stack
        self.container_stack.pop();

        // Get the element and update its end span
        let mut element = self.take_element(match_elem_idx);
        element.end_span = Some(end_span);
        element.span = Span::new(element.span.start, end_span.end);
        self.add_to_parent(HtmlNode::Element(Box::new_in(element, &self.allocator)));
        !unexpected_close_detected
    }

    // ========================================================================
    // Token utilities
    // ========================================================================

    /// Returns the current token.
    fn peek(&self) -> Option<&HtmlToken> {
        self.tokens.get(self.index)
    }

    /// Advances to the next token and returns the current one.
    fn advance(&mut self) -> Option<&HtmlToken> {
        let token = self.tokens.get(self.index);
        if self.index < self.tokens.len() {
            self.index += 1;
        }
        token
    }

    /// Returns true if at end.
    fn at_end(&self) -> bool {
        self.peek().map(|t| t.token_type == HtmlTokenType::Eof).unwrap_or(true)
    }

    /// Creates a span for the given offsets.
    fn make_span(&self, start: u32, end: u32) -> Span {
        Span::new(start, end)
    }

    // ========================================================================
    // Parsing
    // ========================================================================

    /// Parses a single node and adds it to the current container.
    fn parse_and_add_node(&mut self) {
        let Some(token) = self.peek() else { return };

        match token.token_type {
            HtmlTokenType::TagOpenStart
            | HtmlTokenType::ComponentOpenStart
            | HtmlTokenType::IncompleteComponentOpen => {
                self.consume_element_start();
            }
            HtmlTokenType::TagClose | HtmlTokenType::ComponentClose => {
                // Closing tag (</div> or </Comp>) - try to match with open element
                self.consume_element_end();
            }
            HtmlTokenType::Text
            | HtmlTokenType::EncodedEntity
            | HtmlTokenType::Interpolation
            | HtmlTokenType::EscapableRawText
            | HtmlTokenType::RawText => {
                self.close_void_element();
                // All text-like tokens are merged into a single text node
                if let Some(node) = self.consume_text() {
                    self.add_to_parent(node);
                }
            }
            HtmlTokenType::CommentStart => {
                self.close_void_element();
                if let Some(node) = self.parse_comment() {
                    self.add_to_parent(node);
                }
            }
            HtmlTokenType::CdataStart => {
                self.close_void_element();
                // CDATA sections become text nodes
                if let Some(node) = self.parse_cdata() {
                    self.add_to_parent(node);
                }
            }
            HtmlTokenType::BlockOpenStart => {
                self.close_void_element();
                let block = self.read_block_open();
                self.push_block_container(block);
            }
            HtmlTokenType::IncompleteBlockOpen => {
                self.close_void_element();
                self.consume_incomplete_block();
            }
            HtmlTokenType::BlockClose => {
                self.close_void_element();
                self.consume_block_close();
            }
            HtmlTokenType::LetStart => {
                self.close_void_element();
                if let Some(node) = self.parse_let_declaration() {
                    self.add_to_parent(node);
                }
            }
            HtmlTokenType::IncompleteLet => {
                self.close_void_element();
                if let Some(node) = self.parse_incomplete_let_declaration() {
                    self.add_to_parent(node);
                }
            }
            HtmlTokenType::ExpansionFormStart => {
                // Does not close a void element before it, as in Angular.
                if let Some(node) = self.parse_expansion() {
                    self.add_to_parent(node);
                }
            }
            HtmlTokenType::IncompleteTagOpen if !token.name().is_empty() => {
                self.consume_element_start();
            }
            HtmlTokenType::IncompleteTagOpen => {
                // Handle incomplete tag (error recovery)
                if let Some(node) = self.parse_incomplete_tag() {
                    self.add_to_parent(node);
                }
            }
            _ => {
                // Skip unknown tokens.
                self.advance();
            }
        }
    }

    /// Consumes an element start tag and pushes it onto the container stack.
    fn consume_element_start(&mut self) {
        let Some(start_token) = self.advance() else {
            return; // No token to consume
        };
        let start = start_token.start;
        let start_token_end = start_token.end;
        let is_component = matches!(
            start_token.token_type,
            HtmlTokenType::ComponentOpenStart | HtmlTokenType::IncompleteComponentOpen
        );
        // A start tag the lexer could not finish (`<div a`): Angular's
        // `_consumeElementStartTag` still reads its attributes, adds the element without
        // children and reports it.
        let is_incomplete = matches!(
            start_token.token_type,
            HtmlTokenType::IncompleteTagOpen | HtmlTokenType::IncompleteComponentOpen
        );
        // TagOpenStart has parts [prefix, name]
        // ComponentOpenStart has parts [component_name, prefix, tag_name]
        let mut parts = start_token.parts.clone().into_iter();
        let component_name =
            if is_component { parts.next().unwrap_or_default() } else { String::new() };
        let prefix = parts.next().unwrap_or_default();
        let local_name = parts.next().unwrap_or_default();

        // Parse attributes and directives
        let (attrs, directives, comments) = self.parse_attributes_and_directives();

        let prefix = (!prefix.is_empty()).then(|| Ident::from_in(prefix, self.allocator));
        let local_definition = get_html_tag_definition(&local_name);
        // The namespace of the element, or of the host tag of a component, as Angular's `_getPrefix`: its own
        // prefix, or the one its name implies (`svg`), or the one it takes from the element it is in.
        let namespace = prefix
            .as_ref()
            .map(Ident::as_str)
            .or(local_definition.implicit_namespace_prefix)
            .or_else(|| self.inherited_prefix());
        // Angular gives a component without a host tag no tag definition.
        let has_tag_name = !is_component || namespace.is_some() || !local_name.is_empty();
        let passes_down =
            if local_definition.prevent_namespace_inheritance { None } else { namespace };
        let definition = has_tag_name.then(|| tag_definition(namespace, local_definition));
        let is_void = !is_component && definition.as_ref().is_some_and(|def| def.is_void);

        // Check for self-closing (/>) or regular close (>)
        // Track the end position of the consumed closing token
        let (is_self_closing, tag_end) = if let Some(token) = self.peek() {
            if token.token_type == HtmlTokenType::TagOpenEndVoid
                || token.token_type == HtmlTokenType::ComponentOpenEndVoid
            {
                let end_pos = token.end;
                self.advance();

                // Validate self-closing: only void, custom, and foreign elements (those in a
                // namespace) can be self-closed. Angular checks element tags only: a component
                // tag is never reported.
                if !is_component
                    && namespace.is_none()
                    && definition.as_ref().is_some_and(|def| !def.can_self_close && !def.is_void)
                {
                    let err = self.make_span_error(
                        start,
                        start_token_end,
                        format!(
                            "Only void, custom and foreign elements can be self closed \"{}\"",
                            local_name
                        ),
                    );
                    self.errors.push(err);
                }

                (true, Some(end_pos))
            } else if token.token_type == HtmlTokenType::TagOpenEnd
                || token.token_type == HtmlTokenType::ComponentOpenEnd
            {
                let end_pos = token.end;
                self.advance();
                (false, Some(end_pos))
            } else {
                // Angular's `_consumeComponentStartTag` takes one token here whatever it is,
                // which for an unterminated tag is the first one after it.
                if is_component && !self.at_end() {
                    self.advance();
                }
                (false, None)
            }
        } else {
            (false, None)
        };

        // Use the consumed token's end position, not the next token's start
        // This is important when leadingTriviaChars is enabled, as the next token's
        // start may be after stripped trivia
        let end = tag_end.unwrap_or_else(|| self.peek().map(|t| t.start).unwrap_or(start));
        let start_span = self.make_span(start, end);
        let span = self.make_span(start, end);

        // For self-closing elements, end_span equals start_span
        // For void elements or regular elements, end_span is set later or stays None
        let end_span = if is_self_closing { Some(start_span) } else { None };

        // For regular tags, the name includes the namespace prefix if it is written
        // Angular uses :prefix:name format for namespaced elements
        let name = if is_component {
            Ident::from_in(component_name, self.allocator)
        } else {
            match &prefix {
                Some(prefix) => Ident::from_in(format!(":{prefix}:{local_name}"), self.allocator),
                None => Ident::from_in(local_name.as_str(), self.allocator),
            }
        };
        let component_tag_name = (is_component && !local_name.is_empty())
            .then(|| Ident::from_in(local_name.as_str(), self.allocator));

        let element = HtmlElement {
            name,
            namespace: namespace.map(Ident::from),
            component_prefix: if is_component { prefix } else { None },
            component_tag_name,
            is_component,
            attrs,
            directives,
            comments,
            children: Vec::new_in(&self.allocator),
            span,
            start_span,
            end_span,
            is_self_closing,
            is_void,
        };

        if is_incomplete {
            let message = format!("Opening tag \"{}\" not terminated.", element.full_name());
            let err = self.make_span_error(start, end, message);
            self.errors.push(err);
        }

        // An element (an optional end tag, or a void element) may end where the new one starts
        if has_tag_name {
            self.close_parent_by_child(namespace, &local_name);
        }

        if is_self_closing || is_incomplete {
            // Self-closing elements are complete immediately
            self.add_to_parent(HtmlNode::Element(Box::new_in(element, &self.allocator)));
        } else {
            // Push onto container stack for child parsing
            self.push_element_container(element, OpenElement { passes_down, definition });
        }
    }

    /// Consumes an element end tag and closes the matching element.
    fn consume_element_end(&mut self) {
        let Some(token) = self.advance() else {
            return; // No token to consume
        };
        let start = token.start;
        let end = token.end;
        let end_span = Span::new(start, end);
        // TagClose has parts [prefix, name]
        // ComponentClose has parts [component_name, prefix, tag_name]
        let is_component = token.token_type == HtmlTokenType::ComponentClose;
        let mut parts = token.parts.clone().into_iter();
        let component_name =
            if is_component { parts.next().unwrap_or_default() } else { String::new() };
        let prefix = parts.next().unwrap_or_default();
        let local_name = parts.next().unwrap_or_default();

        // The end tag gets its namespace as a start tag there would, so `</rect>` closes
        // `<svg:rect>`, which passes its namespace down to the end tag inside it.
        let local_definition = get_html_tag_definition(&local_name);
        let namespace = Some(prefix.as_str())
            .filter(|prefix| !prefix.is_empty())
            .or(local_definition.implicit_namespace_prefix)
            .or_else(|| self.inherited_prefix());

        if is_component {
            let tag_name = Some(local_name.as_str()).filter(|name| !name.is_empty());
            let full_name = component_full_name(&component_name, namespace, tag_name);
            let closed = self.pop_element_container(
                |element| element.is_component && element.full_name() == full_name,
                end_span,
            );
            if !closed {
                let suggestion = self
                    .top_element()
                    .map(|idx| &self.elements[idx])
                    .filter(|top| top.is_component && top.name.as_str() == component_name.as_str());
                let suffix = match suggestion {
                    Some(top) => format!(", did you mean \"{}\"?", top.full_name()),
                    None => ". It may happen when the tag has already been closed by another tag."
                        .to_string(),
                };
                let msg = format!("Unexpected closing tag \"{full_name}\"{suffix}");
                self.errors.push(self.make_span_error(start, end, msg));
            }
            return;
        }

        if namespace.is_none() && local_definition.is_void {
            let msg = format!("Void elements do not have end tags \"{local_name}\"");
            self.errors.push(self.make_span_error(start, end, msg));
            return;
        }
        let closed = self.pop_element_container(
            |element| {
                !element.is_component
                    && element.namespace.as_ref().map(Ident::as_str) == namespace
                    && split_ns_name(element.name.as_str()).1 == local_name
            },
            end_span,
        );
        if !closed {
            let name = merge_ns_and_name(namespace, &local_name);
            let msg = format!(
                "Unexpected closing tag \"{name}\". It may happen when the tag has already been closed by another tag. For more info see https://www.w3.org/TR/html5/syntax.html#closing-elements-that-have-implied-end-tags"
            );
            self.errors.push(self.make_span_error(start, end, msg));
        }
    }

    /// Parses attributes, directives and comments, as Angular's `_consumeAttributesAndDirectives`.
    /// Returns (attributes, directives, comments).
    /// New token sequence: AttrName → AttrQuote? → AttrValueText*/AttrValueInterpolation* → AttrQuote?
    /// Also handles directive tokens (DirectiveName, DirectiveOpen, DirectiveClose) when selectorless is enabled.
    fn parse_attributes_and_directives(
        &mut self,
    ) -> (Vec<'a, HtmlAttribute<'a>>, Vec<'a, HtmlDirective<'a>>, Vec<'a, HtmlStartTagComment<'a>>)
    {
        let mut attrs = Vec::new_in(&self.allocator);
        let mut directives = Vec::new_in(&self.allocator);
        let mut comments = Vec::new_in(&self.allocator);

        while let Some(token) = self.peek() {
            // A comment between the attributes: Angular's `StartTagComment`.
            if token.token_type == HtmlTokenType::InElementComment {
                let comment = HtmlStartTagComment {
                    value: Ident::from_in(token.value(), self.allocator),
                    is_multi_line: token.parts.get(1).is_some_and(|kind| kind == "multi"),
                    span: self.make_span(token.start, token.end),
                };
                comments.push(comment);
                self.advance();
                continue;
            }

            // Handle directive tokens (selectorless mode)
            if token.token_type == HtmlTokenType::DirectiveName {
                if let Some(directive) = self.parse_directive() {
                    directives.push(directive);
                }
                continue;
            }

            if token.token_type != HtmlTokenType::AttrName {
                break;
            }

            let Some(name_token) = self.advance() else {
                break; // Should not happen after peek, but handle gracefully
            };
            // Include namespace prefix if present (e.g., xlink:href -> :xlink:href)
            // Angular uses :prefix:name format for namespaced attributes
            let prefix = name_token.prefix();
            let base_name = name_token.name();
            let name = if prefix.is_empty() {
                base_name.to_string()
            } else {
                format!(":{prefix}:{base_name}")
            };
            let name_start = name_token.start;
            let name_end = name_token.end;
            if prefix.is_empty() && base_name.starts_with(':') {
                let msg = format!(
                    "Invalid attribute name '{base_name}'. Attribute names cannot start with a colon."
                );
                let err = self.make_span_error(name_start, name_end, msg);
                self.errors.push(err);
            }

            // Track the end of the entire attribute (including closing quote)
            let mut attr_end = name_end;

            // Check for value (AttrQuote + AttrValueText/AttrValueInterpolation + AttrQuote)
            // Also collect tokens for proper humanization
            let (value, value_span, value_tokens) = if let Some(tok) = self.peek() {
                if tok.token_type == HtmlTokenType::AttrQuote {
                    self.advance(); // consume opening quote

                    // Collect value parts and tokens
                    let mut value_text = String::new();
                    let mut tokens: std::vec::Vec<(
                        InterpolatedTokenType,
                        std::vec::Vec<String>,
                        Span,
                    )> = std::vec::Vec::new();
                    let value_start = self.peek().map(|t| t.start).unwrap_or(name_end);
                    let mut value_end = value_start;

                    while let Some(val_tok) = self.peek() {
                        match val_tok.token_type {
                            HtmlTokenType::AttrValueText => {
                                let tok_val = val_tok.value().to_string();
                                let tok_start = val_tok.start;
                                let tok_end = val_tok.end;
                                push_joined(&mut value_text, &tok_val);
                                value_end = tok_end;
                                self.advance();
                                let tok_span = self.make_span(tok_start, tok_end);
                                tokens.push((InterpolatedTokenType::Text, vec![tok_val], tok_span));
                            }
                            HtmlTokenType::AttrValueInterpolation => {
                                // Interpolation parts: [startMarker, expression, endMarker]
                                let tok_parts: std::vec::Vec<String> =
                                    val_tok.parts.iter().map(|s| s.to_string()).collect();
                                let tok_start = val_tok.start;
                                let tok_end = val_tok.end;
                                // For backward compatibility, decode HTML entities in interpolation
                                let joined = tok_parts.join("");
                                push_joined(&mut value_text, &decode_entities_in_string(&joined));
                                value_end = tok_end;
                                self.advance();
                                let tok_span = self.make_span(tok_start, tok_end);
                                tokens.push((
                                    InterpolatedTokenType::Interpolation,
                                    tok_parts,
                                    tok_span,
                                ));
                            }
                            HtmlTokenType::EncodedEntity => {
                                // Encoded entity parts: [decodedValue, originalEntity]
                                let decoded = val_tok
                                    .parts
                                    .first()
                                    .map(|s| s.to_string())
                                    .unwrap_or_default();
                                let encoded =
                                    val_tok.parts.get(1).map(|s| s.to_string()).unwrap_or_default();
                                let tok_start = val_tok.start;
                                let tok_end = val_tok.end;
                                push_joined(&mut value_text, &decoded);
                                value_end = tok_end;
                                self.advance();
                                let tok_span = self.make_span(tok_start, tok_end);
                                tokens.push((
                                    InterpolatedTokenType::EncodedEntity,
                                    vec![decoded, encoded],
                                    tok_span,
                                ));
                            }
                            HtmlTokenType::AttrQuote => {
                                // Include closing quote in attribute span
                                attr_end = val_tok.end;
                                self.advance(); // consume closing quote
                                break;
                            }
                            _ => break,
                        }
                    }

                    let vs = self.make_span(value_start, value_end);
                    (value_text, Some(vs), Some(tokens))
                } else if tok.token_type == HtmlTokenType::AttrValueText
                    || tok.token_type == HtmlTokenType::AttrValueInterpolation
                {
                    // Unquoted attribute value - may have multiple tokens (text + interpolation)
                    let mut value_text = String::new();
                    let mut tokens: std::vec::Vec<(
                        InterpolatedTokenType,
                        std::vec::Vec<String>,
                        Span,
                    )> = std::vec::Vec::new();
                    let value_start = tok.start;
                    let mut value_end = tok.start;

                    while let Some(val_tok) = self.peek() {
                        match val_tok.token_type {
                            HtmlTokenType::AttrValueText => {
                                let tok_val = val_tok.value().to_string();
                                let tok_start = val_tok.start;
                                let tok_end = val_tok.end;
                                push_joined(&mut value_text, &tok_val);
                                value_end = tok_end;
                                self.advance();
                                let tok_span = self.make_span(tok_start, tok_end);
                                tokens.push((InterpolatedTokenType::Text, vec![tok_val], tok_span));
                            }
                            HtmlTokenType::AttrValueInterpolation => {
                                // Interpolation parts: [startMarker, expression, endMarker]
                                let tok_parts: std::vec::Vec<String> =
                                    val_tok.parts.iter().map(|s| s.to_string()).collect();
                                let tok_start = val_tok.start;
                                let tok_end = val_tok.end;
                                // For backward compatibility, decode HTML entities in interpolation
                                let joined = tok_parts.join("");
                                push_joined(&mut value_text, &decode_entities_in_string(&joined));
                                value_end = tok_end;
                                self.advance();
                                let tok_span = self.make_span(tok_start, tok_end);
                                tokens.push((
                                    InterpolatedTokenType::Interpolation,
                                    tok_parts,
                                    tok_span,
                                ));
                            }
                            HtmlTokenType::EncodedEntity => {
                                // Encoded entity parts: [decodedValue, originalEntity]
                                let decoded = val_tok.parts.first().cloned().unwrap_or_default();
                                let encoded = val_tok.parts.get(1).cloned().unwrap_or_default();
                                let tok_start = val_tok.start;
                                let tok_end = val_tok.end;
                                push_joined(&mut value_text, &decoded);
                                value_end = tok_end;
                                self.advance();
                                let tok_span = self.make_span(tok_start, tok_end);
                                tokens.push((
                                    InterpolatedTokenType::EncodedEntity,
                                    vec![decoded, encoded],
                                    tok_span,
                                ));
                            }
                            _ => break,
                        }
                    }

                    attr_end = value_end;
                    let vs = self.make_span(value_start, value_end);
                    (value_text, Some(vs), Some(tokens))
                } else {
                    (String::new(), None, None)
                }
            } else {
                (String::new(), None, None)
            };

            let span = self.make_span(name_start, attr_end);
            let name_span = self.make_span(name_start, name_end);

            // Convert tokens to arena-allocated format
            let arena_value_tokens = value_tokens.map(|tokens| {
                let mut arena_tokens = Vec::new_in(&self.allocator);
                for (token_type, parts, tok_span) in tokens {
                    let mut arena_parts = Vec::new_in(&self.allocator);
                    for part in parts {
                        arena_parts.push(Ident::from_in(part, &self.allocator));
                    }
                    arena_tokens.push(InterpolatedToken {
                        token_type,
                        parts: arena_parts,
                        span: tok_span,
                    });
                }
                arena_tokens
            });

            let attr = HtmlAttribute {
                name: Ident::from_in(name, &self.allocator),
                value: Ident::from_in(value, &self.allocator),
                span,
                name_span,
                value_span,
                value_tokens: arena_value_tokens,
            };
            attrs.push(attr);
        }

        (attrs, directives, comments)
    }

    /// Checks if the current parent element should have its leading LF stripped.
    /// According to HTML spec, the first LF after textarea, pre, and listing start tags
    /// should be ignored.
    fn should_strip_leading_lf(&self) -> bool {
        self.top_element().is_some_and(|idx| {
            self.elements[idx].children.is_empty()
                && self.open_elements[idx]
                    .definition
                    .as_ref()
                    .is_some_and(|def| def.ignore_first_lf)
        })
    }

    /// Consumes text content (Text, Interpolation, EncodedEntity tokens).
    /// Ported from Angular's `_consumeText` method.
    /// This is the unified text parser that collects tokens for whitespace transforms.
    fn consume_text(&mut self) -> Option<HtmlNode<'a>> {
        let first_token = self.advance()?;

        // Extract values from first token before any further borrowing
        let start = first_token.start;
        let mut end = first_token.end;
        // Capture full_start from the first token for source map accuracy
        let full_start = first_token.full_start;
        let first_token_type = first_token.token_type;
        let first_token_parts: std::vec::Vec<String> =
            first_token.parts.iter().map(|s| s.to_string()).collect();

        // Collect all tokens for the Text node
        let mut tokens: std::vec::Vec<(InterpolatedTokenType, std::vec::Vec<String>, Span)> =
            std::vec::Vec::new();

        // Build the decoded text value while collecting tokens
        let mut text = String::new();

        // Process first token
        let first_span = self.make_span(start, end);
        match first_token_type {
            HtmlTokenType::Text | HtmlTokenType::EscapableRawText | HtmlTokenType::RawText => {
                let mut value = first_token_parts.first().cloned().unwrap_or_default();
                // Strip leading LF for textarea, pre, and listing elements (HTML spec). As in Angular, the LF
                // is that of the first token: one written as an entity (`<pre>&#10;`) is kept.
                if value.starts_with('\n') && self.should_strip_leading_lf() {
                    value.remove(0);
                }
                text.push_str(&value);
                tokens.push((InterpolatedTokenType::Text, vec![value], first_span));
            }
            HtmlTokenType::Interpolation => {
                // For backward compatibility, decode HTML entities in interpolation
                // (same as Angular's _consumeText in parser.ts)
                let joined = first_token_parts.join("");
                let decoded_expr = decode_entities_in_string(&joined);
                text.push_str(&decoded_expr);
                tokens.push((InterpolatedTokenType::Interpolation, first_token_parts, first_span));
            }
            HtmlTokenType::EncodedEntity => {
                let decoded = first_token_parts.first().cloned().unwrap_or_default();
                let encoded = first_token_parts.get(1).cloned().unwrap_or_default();
                text.push_str(&decoded);
                tokens.push((
                    InterpolatedTokenType::EncodedEntity,
                    vec![decoded, encoded],
                    first_span,
                ));
            }
            _ => {}
        }

        // Merge adjacent Text, Interpolation, EncodedEntity tokens.
        // IMPORTANT: Do NOT include EscapableRawText/RawText here.
        // Angular's parser (parser.ts _consumeText) only continues for TEXT, INTERPOLATION,
        // and ENCODED_ENTITY tokens. Inside raw text elements like <textarea>, <script>, <style>,
        // <pre>, text tokens after entities are of type ESCAPABLE_RAW_TEXT, not TEXT.
        // By not including them here, we match Angular's behavior of creating separate text nodes
        // when there's an encoded entity (like &#10;) inside a raw text element.
        // See: https://github.com/angular/angular/blob/main/packages/compiler/src/ml_parser/parser.ts
        while let Some(next_tok) = self.peek() {
            match next_tok.token_type {
                HtmlTokenType::Text
                | HtmlTokenType::Interpolation
                | HtmlTokenType::EncodedEntity => {
                    // Safety: peek() just returned Some, so advance() should too
                    let Some(tok) = self.advance() else { break };
                    let tok_type = tok.token_type;
                    let tok_parts: std::vec::Vec<String> =
                        tok.parts.iter().map(|s| s.to_string()).collect();
                    let tok_start = tok.start;
                    let tok_end = tok.end;
                    end = tok_end;

                    let tok_span = self.make_span(tok_start, tok_end);

                    match tok_type {
                        HtmlTokenType::Text => {
                            let value = tok_parts.first().cloned().unwrap_or_default();
                            push_joined(&mut text, &value);
                            tokens.push((InterpolatedTokenType::Text, vec![value], tok_span));
                        }
                        HtmlTokenType::Interpolation => {
                            // For backward compatibility, decode HTML entities in interpolation
                            // (same as Angular's _consumeText in parser.ts)
                            let joined = tok_parts.join("");
                            let decoded_expr = decode_entities_in_string(&joined);
                            text.push_str(&decoded_expr);
                            tokens.push((
                                InterpolatedTokenType::Interpolation,
                                tok_parts,
                                tok_span,
                            ));
                        }
                        HtmlTokenType::EncodedEntity => {
                            let decoded = tok_parts.first().cloned().unwrap_or_default();
                            let encoded = tok_parts.get(1).cloned().unwrap_or_default();
                            push_joined(&mut text, &decoded);
                            tokens.push((
                                InterpolatedTokenType::EncodedEntity,
                                vec![decoded, encoded],
                                tok_span,
                            ));
                        }
                        _ => {}
                    }
                }
                _ => break,
            }
        }

        // Angular only creates text nodes when the text has content.
        // See Angular's parser.ts `_consumeText`: `if (text.length > 0) { ... }`
        // Skip if text value is empty or there are no tokens at all.
        if text.is_empty() || tokens.is_empty() {
            return None;
        }

        // Convert to arena-allocated tokens
        let mut arena_tokens = Vec::new_in(&self.allocator);
        for (token_type, parts, span) in tokens {
            let mut arena_parts = Vec::new_in(&self.allocator);
            for part in parts {
                arena_parts.push(Ident::from_in(part, &self.allocator));
            }
            arena_tokens.push(InterpolatedToken { token_type, parts: arena_parts, span });
        }

        let span = self.make_span(start, end);
        let text_node = HtmlText {
            value: Ident::from_in(text, &self.allocator),
            span,
            full_start,
            tokens: arena_tokens,
        };
        Some(HtmlNode::Text(Box::new_in(text_node, &self.allocator)))
    }

    /// Parses an incomplete tag (error recovery).
    /// Creates an element with no children and no end tag.
    fn parse_incomplete_tag(&mut self) -> Option<HtmlNode<'a>> {
        let token = self.advance()?;
        let start = token.start;
        let end = token.end;

        // IncompleteTagOpen has parts [prefix, name]
        let tag_name = token.name().to_string();

        // Skip if name is empty
        if tag_name.is_empty() {
            // Report error but don't create element
            let err = self.make_error(start, "Unexpected '<' in text");
            self.errors.push(err);
            return None;
        }

        let span = self.make_span(start, end);
        let start_span = span.clone();

        // Report parse error
        let err = self.make_error(start, format!("Unexpected end of tag '{}'", tag_name));
        self.errors.push(err);

        // Create element with no end span (incomplete)
        // Note: is_self_closing is false because this is an incomplete tag, not explicitly self-closing
        let element = HtmlElement {
            name: Ident::from_in(tag_name.clone(), &self.allocator),
            component_prefix: None,
            component_tag_name: None,
            is_component: false,
            attrs: Vec::new_in(&self.allocator),
            directives: Vec::new_in(&self.allocator),
            comments: Vec::new_in(&self.allocator),
            children: Vec::new_in(&self.allocator),
            namespace: None,
            span,
            start_span,
            end_span: None,
            is_self_closing: false,
            is_void: is_void_element(&tag_name),
        };
        Some(HtmlNode::Element(Box::new_in(element, &self.allocator)))
    }

    /// Parses a comment.
    /// In the new lexer: CommentStart → RawText (content) → CommentEnd
    fn parse_comment(&mut self) -> Option<HtmlNode<'a>> {
        let start_token = self.advance()?; // consume CommentStart
        let start = start_token.start;
        // Without an end, Angular's `_consumeComment` keeps the span of the `<!--`.
        let start_token_end = start_token.end;

        // Get comment content from RawText token
        let value = if let Some(tok) = self.peek() {
            if tok.token_type == HtmlTokenType::RawText {
                let v = tok.value().to_string();
                self.advance();
                v
            } else {
                String::new()
            }
        } else {
            String::new()
        };

        // Skip CommentEnd token
        let end = if let Some(tok) = self.peek() {
            if tok.token_type == HtmlTokenType::CommentEnd {
                let e = tok.end;
                self.advance();
                e
            } else {
                start_token_end
            }
        } else {
            start_token_end
        };

        let span = self.make_span(start, end);
        let comment = HtmlComment { value: Ident::from_in(value, &self.allocator), span };
        Some(HtmlNode::Comment(Box::new_in(comment, &self.allocator)))
    }

    /// Parses a CDATA section and converts it to a text node, as Angular's `_consumeCdata`: the
    /// text is read as any other, so an empty one makes no node.
    /// In the lexer: CdataStart → RawText (content) → CdataEnd
    fn parse_cdata(&mut self) -> Option<HtmlNode<'a>> {
        self.advance()?; // consume CdataStart
        let node = match self.peek() {
            Some(tok) if tok.token_type == HtmlTokenType::RawText => self.consume_text(),
            _ => None,
        };
        if self.peek().is_some_and(|tok| tok.token_type == HtmlTokenType::CdataEnd) {
            self.advance();
        }
        node
    }

    /// Parses a @let declaration.
    /// In the new lexer: LetStart (with name in value()) → LetValue → LetEnd/IncompleteLet
    fn parse_let_declaration(&mut self) -> Option<HtmlNode<'a>> {
        let start_token = self.advance()?; // consume LetStart
        let start = start_token.start;
        let start_end = start_token.end;

        // In the new lexer, LetStart contains the variable name in its parts
        let name = start_token.value().to_string();
        // Name span should cover just the variable name, which ends at start_end
        // and starts at start_end - name.len()
        let name_start = start_end - name.len() as u32;
        let name_span = self.make_span(name_start, start_end);

        // Get value expression. Without one, Angular's `_consumeLet` reports the
        // declaration over its start (`@let x`) and drops it.
        let (value_text, value_span) = match self.peek() {
            Some(tok) if tok.token_type == HtmlTokenType::LetValue => {
                let v = tok.value().to_string();
                let vs = self.make_span(tok.start, tok.end);
                self.advance();
                (v, vs)
            }
            _ => {
                let err = self.make_span_error(
                    start,
                    start_end,
                    format!("Invalid @let declaration \"{name}\". Declaration must have a value."),
                );
                self.errors.push(err);
                return None;
            }
        };

        // Skip LetEnd or IncompleteLet token.
        // The sourceSpan ends at the end of the LetEnd token, i.e. *after* the
        // terminating semicolon (Angular v22: `end = endToken.sourceSpan.end`).
        let end = if let Some(tok) = self.peek() {
            if tok.token_type == HtmlTokenType::LetEnd {
                // LetEnd is the semicolon - span should include it
                let e = tok.end;
                self.advance();
                e
            } else if tok.token_type == HtmlTokenType::IncompleteLet {
                // Incomplete let - include the whole thing
                let e = tok.end;
                self.advance();
                e
            } else {
                value_span.end
            }
        } else {
            value_span.end
        };

        let span = self.make_span(start, end);

        // Parse the value expression using the expression parser
        let expr_parser = BindingParser::with_syntax(self.allocator, self.syntax);
        let value_str = self.allocator.alloc_str(&value_text);
        let parse_result = expr_parser.parse_binding(value_str, value_span);

        let let_decl = HtmlLetDeclaration {
            name: Ident::from_in(name, &self.allocator),
            value: parse_result.ast,
            span,
            name_span,
            value_span,
        };

        Some(HtmlNode::LetDeclaration(Box::new_in(let_decl, &self.allocator)))
    }

    /// Parses an incomplete @let declaration, reporting it and salvaging a node
    /// when it has a name (Angular's `_consumeIncompleteLet`).
    fn parse_incomplete_let_declaration(&mut self) -> Option<HtmlNode<'a>> {
        let token = self.advance()?; // consume IncompleteLet
        let (start, end) = (token.start, token.end);
        let name = token.value().to_string();

        let name_string = if name.is_empty() { String::new() } else { format!(" \"{name}\"") };
        // Reported over the whole token, as Angular's `_consumeIncompleteLet`.
        let err = self.make_span_error(
            start,
            end,
            format!(
                "Incomplete @let declaration{name_string}. @let declarations must be written as `@let <name> = <value>;`"
            ),
        );
        self.errors.push(err);

        if name.is_empty() {
            return None;
        }

        // The name span runs from the last occurrence of the name to the end of the token.
        let token_text = &self.source_file.content[start as usize..end as usize];
        let name_offset = token_text.rfind(name.as_str()).unwrap_or(0);
        let name_start = start + u32::try_from(name_offset).unwrap_or(0);
        let value_span = self.make_span(start, start);
        let value = BindingParser::with_syntax(self.allocator, self.syntax)
            .parse_binding("", value_span)
            .ast;

        let let_decl = HtmlLetDeclaration {
            name: Ident::from_in(name, self.allocator),
            value,
            span: self.make_span(start, end),
            name_span: self.make_span(name_start, end),
            value_span,
        };
        Some(HtmlNode::LetDeclaration(Box::new_in(let_decl, &self.allocator)))
    }

    /// Parses an ICU expansion form. ICUs are parsed recursively, so this bounds
    /// the recursion: an ICU and each of its cases are a level each, and past
    /// `max_depth`, the rest of the input is skipped.
    fn parse_expansion(&mut self) -> Option<HtmlNode<'a>> {
        if self.icu_depth * 2 >= self.max_depth {
            let start = self.peek()?.start;
            self.too_deep.get_or_insert(start);
            self.errors_before_skip.get_or_insert(self.errors.len());
            self.index = self.tokens.len();
            return None;
        }
        self.icu_depth += 1;
        let node = self.parse_expansion_form();
        self.icu_depth -= 1;
        node
    }

    fn parse_expansion_form(&mut self) -> Option<HtmlNode<'a>> {
        let start_token = self.advance()?; // consume ExpansionFormStart
        let start = start_token.start;
        self.check_depth(start);

        // Get switch value (RawText)
        let (switch_value, switch_value_span) = if let Some(tok) = self.peek() {
            if tok.token_type == HtmlTokenType::RawText {
                let v = tok.value().to_string();
                let vs = self.make_span(tok.start, tok.end);
                self.advance();
                (v, vs)
            } else {
                (String::new(), self.make_span(start, start))
            }
        } else {
            (String::new(), self.make_span(start, start))
        };

        // Get expansion type (RawText)
        let expansion_type = if let Some(tok) = self.peek() {
            if tok.token_type == HtmlTokenType::RawText {
                let v = tok.value().to_string();
                self.advance();
                v
            } else {
                String::new()
            }
        } else {
            String::new()
        };

        // Parse cases. As Angular's `_consumeExpansion`, a case with an error drops
        // the whole expansion, and anything but its `}` after the cases is an error.
        let mut cases = Vec::new_in(&self.allocator);
        while self.peek().is_some_and(|tok| tok.token_type == HtmlTokenType::ExpansionCaseValue) {
            cases.push(self.parse_expansion_case()?);
        }

        // Consume ExpansionFormEnd
        let end = match self.peek() {
            Some(tok) if tok.token_type == HtmlTokenType::ExpansionFormEnd => {
                let e = tok.end;
                self.advance();
                e
            }
            tok => {
                let (at, at_end) = tok.map_or((start, start), |t| (t.start, t.end));
                let err = self.make_span_error(at, at_end, "Invalid ICU message. Missing '}'.");
                self.errors.push(err);
                return None;
            }
        };

        let span = self.make_span(start, end);

        let expansion = HtmlExpansion {
            switch_value: Ident::from_in(switch_value, &self.allocator),
            expansion_type: Ident::from_in(expansion_type, &self.allocator),
            cases,
            span,
            switch_value_span,
            in_i18n_block: false, // Set by i18n processing when inside i18n blocks
        };

        Some(HtmlNode::Expansion(Box::new_in(expansion, &self.allocator)))
    }

    /// Parses a single expansion case.
    ///
    /// This follows Angular's approach: we parse the expansion case content
    /// in isolation, collecting nodes separately from the main container stack.
    fn parse_expansion_case(&mut self) -> Option<HtmlExpansionCase<'a>> {
        let value_token = self.advance()?; // consume ExpansionCaseValue
        let case_start = value_token.start;
        let value = value_token.value().to_string();
        let value_start = value_token.start;
        let value_end = value_token.end;
        let value_span = self.make_span(value_start, value_end);

        // Consume ExpansionCaseExpStart
        let (brace_start, exp_start) = match self.peek() {
            Some(tok) if tok.token_type == HtmlTokenType::ExpansionCaseExpStart => {
                (tok.start, tok.end)
            }
            tok => {
                let (at, at_end) = tok.map_or((value_end, value_end), |t| (t.start, t.end));
                let err = self.make_span_error(at, at_end, "Invalid ICU message. Missing '{'.");
                self.errors.push(err);
                return None;
            }
        };
        // As Angular's `_collectExpansionExpTokens`, find the case's `}` first. A case
        // without it is reported at its `{` and its tokens are dropped unparsed.
        let case_end = match self.collect_expansion_case(self.index) {
            Ok(end) => end,
            Err(stop) => {
                self.index = stop;
                let err = self.make_span_error(
                    brace_start,
                    exp_start,
                    "Invalid ICU message. Missing '}'.",
                );
                self.errors.push(err);
                return None;
            }
        };
        self.advance();
        let errors_before = self.errors.len();

        // Parse expansion content in isolation
        // Following Angular's approach: save current state, parse content, restore state
        // This ensures elements inside expansion cases go to the expansion, not the parent
        let saved_root_nodes = std::mem::take(&mut self.root_nodes);
        let saved_container_stack = std::mem::take(&mut self.container_stack);
        let saved_elements = std::mem::take(&mut self.elements);
        let saved_open_elements = std::mem::take(&mut self.open_elements);
        let saved_blocks = std::mem::take(&mut self.blocks);
        let saved_block_ns = std::mem::take(&mut self.block_ns);
        // The case's nodes are inside the set-aside containers, the ICU and the case.
        let saved_outer_depth = self.outer_depth;
        self.outer_depth += saved_container_stack.len() + 2;

        // Parse content until the case's `}`. Angular runs a full `_TreeBuilder`
        // over the case body, so blocks, @let declarations and comments get real
        // nodes — and an `IncompleteBlockOpen` produces its "Incomplete block"
        // diagnostic instead of being skipped silently. The tokens a nested ICU
        // with an error leaves unread are read here as that builder reads them.
        while self.index < case_end {
            self.parse_and_add_node();
        }

        // A block left open at the case's `}` is unclosed, same as at EOF in the
        // main loop (Angular builds the case with its own `_TreeBuilder`).
        for container in &self.container_stack {
            if let ContainerIndex::Block(idx) = *container {
                let err = self.unclosed_block_error(&self.blocks[idx]);
                self.errors.push(err);
            }
        }
        // Close any unclosed elements within this expansion case
        while let Some(container) = self.container_stack.pop() {
            match container {
                ContainerIndex::Element(idx) => {
                    let element = self.take_element(idx);
                    self.add_to_parent(HtmlNode::Element(Box::new_in(element, &self.allocator)));
                }
                ContainerIndex::Block(idx) => {
                    let block = self.take_block(idx);
                    self.add_to_parent(HtmlNode::Block(Box::new_in(block, &self.allocator)));
                }
            }
        }

        // Collect parsed nodes and restore state
        let expansion_nodes = std::mem::replace(&mut self.root_nodes, saved_root_nodes);
        self.container_stack = saved_container_stack;
        self.elements = saved_elements;
        self.open_elements = saved_open_elements;
        self.blocks = saved_blocks;
        self.block_ns = saved_block_ns;
        self.outer_depth = saved_outer_depth;

        // Convert to allocator vec
        let mut expansion = Vec::new_in(&self.allocator);
        for node in expansion_nodes {
            expansion.push(node);
        }

        // Consume ExpansionCaseExpEnd. A case whose content has an error drops the
        // expansion, as Angular's `_parseExpansionCase`.
        self.index = case_end;
        let exp_end = self.advance().map_or(exp_start, |tok| tok.end);
        if self.errors.len() > errors_before {
            return None;
        }

        let span = self.make_span(case_start, exp_end);
        let expansion_span = self.make_span(exp_start, exp_end);

        Some(HtmlExpansionCase {
            value: Ident::from_in(value, &self.allocator),
            expansion,
            span,
            value_span,
            expansion_span,
        })
    }

    /// Angular's `_collectExpansionExpTokens`: the index of the `ExpansionCaseExpEnd`
    /// that closes the case opened at `start` (an `ExpansionCaseExpStart`), or the
    /// index where the case breaks off (a `}` closing something else, or EOF).
    ///
    /// The ends of the cases nested inside are stored on the way, so a nested case
    /// (which cannot break off when its parent did not) is not scanned again.
    fn collect_expansion_case(&mut self, start: usize) -> Result<usize, usize> {
        if let Some(&end) = self.case_ends.get(&start) {
            return Ok(end);
        }
        let mut stack = vec![(HtmlTokenType::ExpansionCaseExpStart, start)];
        let mut i = start + 1;
        loop {
            let Some(tok) = self.tokens.get(i) else { return Err(i.min(self.tokens.len())) };
            match tok.token_type {
                HtmlTokenType::ExpansionFormStart | HtmlTokenType::ExpansionCaseExpStart => {
                    stack.push((tok.token_type, i));
                }
                HtmlTokenType::ExpansionCaseExpEnd => match stack.last() {
                    Some(&(HtmlTokenType::ExpansionCaseExpStart, open)) => {
                        stack.pop();
                        self.case_ends.insert(open, i);
                        if stack.is_empty() {
                            return Ok(i);
                        }
                    }
                    _ => return Err(i),
                },
                HtmlTokenType::ExpansionFormEnd => match stack.last() {
                    Some(&(HtmlTokenType::ExpansionFormStart, _)) => {
                        stack.pop();
                    }
                    _ => return Err(i),
                },
                HtmlTokenType::Eof => return Err(i),
                _ => {}
            }
            i += 1;
        }
    }

    /// Consumes a block open (@if, @for, etc.) and pushes it onto the container stack.
    fn read_block_open(&mut self) -> HtmlBlock<'a> {
        // Callers dispatch on a peeked token, so there is always one to consume.
        let token = self.advance().expect("block open token");
        let name = token.value().to_string();
        let start = token.start;
        let name_end = token.end;

        let block_type = match name.as_str() {
            "if" => BlockType::If,
            "else" => BlockType::Else,
            // Match Angular's ELSE_IF_PATTERN: /^else[^\S\r\n]+if/
            // Any block name starting with "else " followed by "if" (e.g. "else if",
            // "else ifx") is classified as ElseIf, matching Angular's regex-based
            // connected-block detection.
            _ if is_else_if_pattern(&name) => BlockType::ElseIf,
            "for" => BlockType::For,
            "empty" => BlockType::Empty,
            "switch" => BlockType::Switch,
            "case" => BlockType::Case,
            "default" => BlockType::Default,
            "defer" => BlockType::Defer,
            "placeholder" => BlockType::Placeholder,
            "loading" => BlockType::Loading,
            "boundary" if self.syntax.boundary_blocks => BlockType::Boundary,
            "error" => BlockType::Error,
            "content" if self.syntax.content_blocks => BlockType::Content,
            _ => BlockType::Unknown,
        };

        // Collect block parameters
        let mut parameters = Vec::new_in(&self.allocator);
        while let Some(tok) = self.peek() {
            if tok.token_type == HtmlTokenType::BlockParameter {
                let Some(param_token) = self.advance() else {
                    break; // Should not happen after peek, but handle gracefully
                };
                // Extract values before making immutable borrow
                let param_text = param_token.value().to_string();
                let param_start = param_token.start;
                let param_end = param_token.end;
                let param_span = self.make_span(param_start, param_end);
                parameters.push(HtmlBlockParameter {
                    expression: Ident::from_in(&param_text, &self.allocator),
                    span: param_span,
                });
            } else {
                break;
            }
        }

        // Skip BlockOpenEnd token if present (the `{`)
        if let Some(tok) = self.peek() {
            if tok.token_type == HtmlTokenType::BlockOpenEnd {
                self.advance();
            }
        }

        // Upstream ends the block span at `_peek.sourceSpan.fullStart`; we use
        // `start`. Inert today: `leading_trivia_chars` is never enabled, so
        // `fullStart == start`.
        let end = self.peek().map(|t| t.start).unwrap_or(start);
        let span = self.make_span(start, end);
        let name_span = self.make_span(start, name_end);
        let start_span = self.make_span(start, end);

        HtmlBlock {
            block_type,
            name: Ident::from_in(name, &self.allocator),
            parameters,
            children: Vec::new_in(&self.allocator),
            span,
            name_span,
            start_span,
            end_span: None,
        }
    }

    /// Consumes a block whose header was never completed: its parameters are unclosed
    /// or it has no `{`. The block is kept, empty, and reported.
    ///
    /// Ported from Angular's `_consumeIncompleteBlock`.
    fn consume_incomplete_block(&mut self) {
        let block = self.read_block_open();
        let message = format!(
            "Incomplete block \"{}\". If you meant to write the @ character, \
             you should use the \"&#64;\" HTML entity instead.",
            block.name
        );
        let start = ParseLocation::new(Arc::clone(&self.source_file), block.span.start, 0, 0);
        let end = ParseLocation::new(Arc::clone(&self.source_file), block.span.end, 0, 0);
        self.errors.push(ParseError::new(ParseSourceSpan::new(start, end), message));
        self.add_to_parent(HtmlNode::Block(Box::new_in(block, &self.allocator)));
    }

    /// Parses a directive token sequence: DirectiveName → DirectiveOpen? → attrs → DirectiveClose?
    /// Returns an HtmlDirective node representing the selectorless directive.
    fn parse_directive(&mut self) -> Option<HtmlDirective<'a>> {
        // Consume DirectiveName token
        let name_token = self.advance()?;
        let directive_start = name_token.start;
        let name = name_token.value().to_string();
        let name_end = name_token.end;
        let name_span = self.make_span(directive_start, name_end);

        let mut attrs = Vec::new_in(&self.allocator);
        let mut start_paren_span = None;
        let mut end_paren_span = None;
        let mut directive_end = name_end;

        // Check for DirectiveOpen (opening paren)
        if let Some(tok) = self.peek() {
            if tok.token_type == HtmlTokenType::DirectiveOpen {
                start_paren_span = Some(self.make_span(tok.start, tok.end));
                self.advance(); // consume (

                // Parse attributes within directive
                while let Some(inner_tok) = self.peek() {
                    match inner_tok.token_type {
                        HtmlTokenType::AttrName => {
                            // Parse attribute
                            // Safety: peek() just returned Some, so advance() should too
                            let Some(attr_token) = self.advance() else { break };
                            let attr_name = attr_token.name().to_string();
                            let attr_name_start = attr_token.start;
                            let attr_name_end = attr_token.end;
                            let mut attr_end = attr_name_end;

                            // Check for value
                            let (attr_value, value_span) = if let Some(val_tok) = self.peek() {
                                if val_tok.token_type == HtmlTokenType::AttrQuote {
                                    self.advance(); // consume opening quote

                                    // Collect value parts
                                    let mut value_text = String::new();
                                    let value_start =
                                        self.peek().map(|t| t.start).unwrap_or(attr_name_end);
                                    let mut value_end = value_start;

                                    while let Some(part_tok) = self.peek() {
                                        match part_tok.token_type {
                                            HtmlTokenType::AttrValueText => {
                                                push_joined(&mut value_text, part_tok.value());
                                                value_end = part_tok.end;
                                                self.advance();
                                            }
                                            HtmlTokenType::AttrValueInterpolation => {
                                                if part_tok.parts.len() >= 3 {
                                                    value_text.push_str(&part_tok.parts[0]);
                                                    value_text.push_str(&part_tok.parts[1]);
                                                    value_text.push_str(&part_tok.parts[2]);
                                                } else {
                                                    push_joined(&mut value_text, part_tok.value());
                                                }
                                                value_end = part_tok.end;
                                                self.advance();
                                            }
                                            HtmlTokenType::EncodedEntity => {
                                                push_joined(&mut value_text, part_tok.value());
                                                value_end = part_tok.end;
                                                self.advance();
                                            }
                                            HtmlTokenType::AttrQuote => {
                                                attr_end = part_tok.end;
                                                self.advance(); // consume closing quote
                                                break;
                                            }
                                            _ => break,
                                        }
                                    }

                                    (value_text, Some(self.make_span(value_start, value_end)))
                                } else if val_tok.token_type == HtmlTokenType::AttrValueText {
                                    let v = val_tok.value().to_string();
                                    let vs = self.make_span(val_tok.start, val_tok.end);
                                    attr_end = val_tok.end;
                                    self.advance();
                                    (v, Some(vs))
                                } else {
                                    (String::new(), None)
                                }
                            } else {
                                (String::new(), None)
                            };

                            let attr_span = self.make_span(attr_name_start, attr_end);
                            let attr_name_span = self.make_span(attr_name_start, attr_name_end);

                            attrs.push(HtmlAttribute {
                                name: Ident::from_in(attr_name, &self.allocator),
                                value: Ident::from_in(attr_value, &self.allocator),
                                span: attr_span,
                                name_span: attr_name_span,
                                value_span,
                                value_tokens: None,
                            });
                        }
                        HtmlTokenType::DirectiveClose => {
                            // Safety: peek() just returned Some, so advance() should too
                            let Some(close_tok) = self.advance() else { break };
                            let close_start = close_tok.start;
                            let close_end = close_tok.end;
                            end_paren_span = Some(self.make_span(close_start, close_end));
                            directive_end = close_end;
                            break;
                        }
                        _ => break,
                    }
                }
            }
        }

        let span = self.make_span(directive_start, directive_end);

        Some(HtmlDirective {
            name: Ident::from_in(name, &self.allocator),
            attrs,
            span,
            name_span,
            start_paren_span,
            end_paren_span,
        })
    }

    /// Consumes a block close (`}`) and pops the block from the stack.
    fn consume_block_close(&mut self) {
        let Some(token) = self.advance() else {
            return; // No token to consume
        };
        let start = token.start;
        let end = token.end;
        let end_span = self.make_span(start, end);

        // The innermost open element, which Angular names when the `}` closes it.
        let top_element = self.top_element().map(|idx| self.elements[idx].full_name().into_owned());

        // Pop the block from the stack and add it to the parent
        let (node, unexpected_close) = self.pop_block_container(Some(end_span));
        let found = node.is_some();
        let names_element = unexpected_close && self.syntax.names_element_in_closing_block_error;
        let forgotten = if names_element { top_element } else { None };
        if let Some(node) = node {
            self.add_to_parent(node);
        }
        if !found || unexpected_close {
            let hint = forgotten
                .map(|name| format!("Did you forget to close the <{name}> element? "))
                .unwrap_or_default();
            let brace = if self.syntax.names_element_in_closing_block_error { "`}`" } else { "}" };
            let err = self.make_span_error(
                start,
                end,
                format!(
                    "Unexpected closing block. The block may have been closed earlier. \
                     {hint}If you meant to write the {brace} character, you should use the \
                     \"&#125;\" HTML entity instead."
                ),
            );
            self.errors.push(err);
        }
    }
}

/// Angular's `_getComponentFullName`: the class of a selectorless component and its host tag,
/// which is `ng-component` in a namespace when the tag names none.
fn component_full_name(
    component_name: &str,
    namespace: Option<&str>,
    tag_name: Option<&str>,
) -> String {
    match (namespace, tag_name) {
        (None, None) => component_name.to_string(),
        (None, Some(tag_name)) => format!("{component_name}:{tag_name}"),
        (Some(namespace), tag_name) => {
            format!("{component_name}:{namespace}:{}", tag_name.unwrap_or("ng-component"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_element() {
        let allocator = Allocator::default();
        let parser = HtmlParser::new(&allocator, "<div></div>", "test.html");
        let result = parser.parse();
        assert_eq!(result.nodes.len(), 1);
        assert!(matches!(&result.nodes[0], HtmlNode::Element(_)));
    }

    #[test]
    fn test_parse_self_closing() {
        let allocator = Allocator::default();
        let parser = HtmlParser::new(&allocator, "<input />", "test.html");
        let result = parser.parse();
        assert_eq!(result.nodes.len(), 1);
    }

    #[test]
    fn test_parse_text() {
        let allocator = Allocator::default();
        let parser = HtmlParser::new(&allocator, "Hello world", "test.html");
        let result = parser.parse();
        assert_eq!(result.nodes.len(), 1);
        assert!(matches!(&result.nodes[0], HtmlNode::Text(_)));
    }

    #[test]
    fn test_parse_nested() {
        let allocator = Allocator::default();
        let parser = HtmlParser::new(&allocator, "<div><span>text</span></div>", "test.html");
        let result = parser.parse();
        assert_eq!(result.nodes.len(), 1);
        if let HtmlNode::Element(el) = &result.nodes[0] {
            assert_eq!(el.children.len(), 1);
        }
    }

    #[test]
    fn test_parse_attributes() {
        let allocator = Allocator::default();
        let parser =
            HtmlParser::new(&allocator, "<div id=\"test\" class=\"foo\"></div>", "test.html");
        let result = parser.parse();
        assert_eq!(result.nodes.len(), 1);
        if let HtmlNode::Element(el) = &result.nodes[0] {
            assert_eq!(el.attrs.len(), 2);
        }
    }

    #[test]
    fn test_parse_block_with_children() {
        let allocator = Allocator::default();
        // Template: @if (condition) {<div>content</div>} (no whitespace)
        let parser =
            HtmlParser::new(&allocator, "@if (condition) {<div>content</div>}", "test.html");
        let result = parser.parse();
        assert_eq!(result.errors.len(), 0, "Expected no errors: {:?}", result.errors);
        assert_eq!(result.nodes.len(), 1, "Expected 1 root node");

        if let HtmlNode::Block(block) = &result.nodes[0] {
            assert_eq!(block.name.as_str(), "if");
            assert_eq!(block.block_type, BlockType::If);
            // Find the element child (skip whitespace text nodes)
            let element_count =
                block.children.iter().filter(|c| matches!(c, HtmlNode::Element(_))).count();
            assert_eq!(element_count, 1, "Block should have 1 element child");
            for child in block.children.iter() {
                if let HtmlNode::Element(el) = child {
                    assert_eq!(el.name.as_str(), "div");
                    assert!(el.children.len() >= 1, "Div should have text child");
                }
            }
        } else {
            panic!("Expected Block node");
        }
    }

    #[test]
    fn test_parse_nested_blocks() {
        let allocator = Allocator::default();
        // Template: @if (a) {@if (b) {<span>nested</span>}} (no extra whitespace)
        let parser =
            HtmlParser::new(&allocator, "@if (a) {@if (b) {<span>nested</span>}}", "test.html");
        let result = parser.parse();
        assert_eq!(result.errors.len(), 0, "Expected no errors: {:?}", result.errors);
        assert_eq!(result.nodes.len(), 1);

        if let HtmlNode::Block(outer) = &result.nodes[0] {
            assert_eq!(outer.name.as_str(), "if");
            // Find the inner block (skip whitespace text nodes)
            let inner_blocks: std::vec::Vec<_> =
                outer.children.iter().filter(|c| matches!(c, HtmlNode::Block(_))).collect();
            assert_eq!(inner_blocks.len(), 1, "Outer block should have 1 block child");

            if let HtmlNode::Block(inner) = inner_blocks[0] {
                assert_eq!(inner.name.as_str(), "if");
                // Find element children in inner block
                let element_count =
                    inner.children.iter().filter(|c| matches!(c, HtmlNode::Element(_))).count();
                assert_eq!(element_count, 1, "Inner block should have 1 element child");
            } else {
                panic!("Expected inner Block node");
            }
        } else {
            panic!("Expected outer Block node");
        }
    }

    #[test]
    fn test_parse_for_block() {
        let allocator = Allocator::default();
        let parser = HtmlParser::new(
            &allocator,
            "@for (item of items; track item.id) { <li>{{item.name}}</li> }",
            "test.html",
        );
        let result = parser.parse();
        assert_eq!(result.errors.len(), 0, "Expected no errors: {:?}", result.errors);
        assert_eq!(result.nodes.len(), 1);

        if let HtmlNode::Block(block) = &result.nodes[0] {
            assert_eq!(block.name.as_str(), "for");
            assert_eq!(block.block_type, BlockType::For);
            assert!(block.children.len() >= 1, "For block should have children");
        } else {
            panic!("Expected Block node");
        }
    }

    #[test]
    fn test_parse_unclosed_block_error() {
        let allocator = Allocator::default();
        let parser = HtmlParser::new(&allocator, "@if (x) { <div>no close", "test.html");
        let result = parser.parse();
        // Should report unclosed block error
        assert!(!result.errors.is_empty(), "Expected unclosed block error");
        assert!(
            result.errors.iter().any(|e| e.msg.contains("Unclosed block")),
            "At least one error message should mention unclosed block"
        );
    }

    #[test]
    fn test_parse_let_declaration() {
        let allocator = Allocator::default();
        let parser = HtmlParser::new(&allocator, "@let count = items.length;", "test.html");
        let result = parser.parse();
        assert_eq!(result.errors.len(), 0, "Expected no errors: {:?}", result.errors);
        assert_eq!(result.nodes.len(), 1, "Expected 1 node");

        if let HtmlNode::LetDeclaration(decl) = &result.nodes[0] {
            assert_eq!(decl.name.as_str(), "count");
        } else {
            panic!("Expected LetDeclaration node, got {:?}", result.nodes[0]);
        }
    }

    #[test]
    fn test_parse_let_inside_block() {
        let allocator = Allocator::default();
        let parser = HtmlParser::new(
            &allocator,
            "@if (condition) {@let total = sum(items);<div>{{total}}</div>}",
            "test.html",
        );
        let result = parser.parse();
        assert_eq!(result.errors.len(), 0, "Expected no errors: {:?}", result.errors);
        assert_eq!(result.nodes.len(), 1, "Expected 1 root node");

        if let HtmlNode::Block(block) = &result.nodes[0] {
            // Should have at least the let declaration and div element
            let let_count =
                block.children.iter().filter(|c| matches!(c, HtmlNode::LetDeclaration(_))).count();
            assert_eq!(let_count, 1, "Block should have 1 let declaration");
        } else {
            panic!("Expected Block node");
        }
    }

    // Regression: https://github.com/voidzero-dev/oxc-angular-compiler/issues/290
    // Closing a parent while a non-optional-end-tag child is still open used to be
    // silently accepted, leaving `result.errors` empty.
    #[test]
    fn test_parse_unclosed_inner_tag_reports_error() {
        let allocator = Allocator::default();
        let parser = HtmlParser::new(&allocator, "<div><span></div>", "test.html");
        let result = parser.parse();
        assert!(
            !result.errors.is_empty(),
            "Expected a diagnostic when </div> closes an unclosed <span>"
        );
        assert!(
            result.errors.iter().any(|e| e.msg.contains("Unexpected closing tag \"div\"")),
            "Diagnostic should mention the closing tag that triggered the implicit close, got: {:?}",
            result.errors
        );
        // Recovery must still produce an AST for the outer <div>.
        assert_eq!(result.nodes.len(), 1, "Recovery should still yield the outer element");
    }

    #[test]
    fn test_parse_mismatched_close_does_not_error_for_optional_end_tag() {
        // `<li>` has closed_by_parent = true, so closing the surrounding <ul> after an
        // unclosed <li> should remain silent (mirrors Angular's reference parser).
        let allocator = Allocator::default();
        let parser = HtmlParser::new(&allocator, "<ul><li>item</ul>", "test.html");
        let result = parser.parse();
        assert!(
            result.errors.is_empty(),
            "Implicitly closing optional-end-tag elements should not emit errors, got: {:?}",
            result.errors
        );
    }

    #[test]
    fn test_parse_multiple_unclosed_inner_tags_reports_error() {
        let allocator = Allocator::default();
        let parser = HtmlParser::new(&allocator, "<section><div><span></section>", "test.html");
        let result = parser.parse();
        assert!(
            result.errors.iter().any(|e| e.msg.contains("Unexpected closing tag \"section\"")),
            "Should report unexpected closing tag when </section> skips past open <div>/<span>, got: {:?}",
            result.errors
        );
    }
}
