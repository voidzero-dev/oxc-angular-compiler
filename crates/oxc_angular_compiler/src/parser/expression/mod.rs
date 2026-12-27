//! Angular expression parser.
//!
//! Parses Angular binding expressions including:
//! - Interpolations: `{{ expression }}`
//! - Property bindings: `[property]="expression"`
//! - Event bindings: `(event)="handler($event)"`
//! - Two-way bindings: `[(ngModel)]="property"`
//! - Pipes: `value | pipeName:arg1:arg2`
//! - Safe navigation: `object?.property`
//! - Template microsyntax: `*ngFor="let item of items"`

mod lexer;
mod parser;
mod serializer;
mod simple_checker;

pub use lexer::*;
pub use parser::*;
pub use serializer::serialize_expression;
pub use simple_checker::*;

use oxc_allocator::Allocator;
use oxc_span::Span;
use oxc_str::Ident;

use crate::ast::expression::{
    AbsoluteSourceSpan, AngularExpression, TemplateBinding, TemplateBindingIdentifier,
};
use crate::parser::{InterpolationMarkers, TemplateSyntax};

/// Result of parsing template bindings (microsyntax).
pub struct TemplateBindingParseResult<'a> {
    /// The parsed bindings.
    pub bindings: oxc_allocator::Vec<'a, TemplateBinding<'a>>,
    /// Any parsing errors.
    pub errors: std::vec::Vec<String>,
    /// Any warnings.
    pub warnings: std::vec::Vec<String>,
}

/// Result of stripping comments from an expression.
pub struct StripCommentsResult<'a> {
    /// The stripped expression (without comment).
    pub stripped: &'a str,
    /// Whether a comment was found.
    pub has_comments: bool,
    /// The position where the comment starts (if any).
    pub comment_start: Option<usize>,
}

/// Finds the start of a `//` comment outside string quotes.
///
/// Like Angular's `_commentStart`, a backslash skips the next character, so
/// `/^\//` and `'it\'s'` do not start a comment
/// (see [`TemplateSyntax::escapes_before_comments`]).
///
/// Returns `None` if no comment is found, or the byte position of `//`.
pub fn find_comment_start(input: &str, syntax: TemplateSyntax) -> Option<usize> {
    let bytes = input.as_bytes();
    let mut outer_quote: Option<u8> = None;

    let mut chars = bytes.iter().copied().enumerate();
    while let Some((i, ch)) = chars.next() {
        match ch {
            // Angular's _commentStart skips escaped slashes and quotes alike.
            b'\\' if syntax.escapes_before_comments => {
                chars.next();
            }
            b'/' if outer_quote.is_none() && bytes.get(i + 1) == Some(&b'/') => return Some(i),
            _ if outer_quote == Some(ch) => outer_quote = None,
            b'\'' | b'"' | b'`' if outer_quote.is_none() => outer_quote = Some(ch),
            _ => {}
        }
    }

    None
}

/// Strips `//` comments from an expression, respecting string quotes.
pub fn strip_comments(input: &str, syntax: TemplateSyntax) -> StripCommentsResult<'_> {
    match find_comment_start(input, syntax) {
        Some(pos) => StripCommentsResult {
            stripped: &input[..pos],
            has_comments: true,
            comment_start: Some(pos),
        },
        None => StripCommentsResult { stripped: input, has_comments: false, comment_start: None },
    }
}

/// Whether an interpolation's expression is only a comment (`{{ // c }}`).
///
/// As Angular's `parseInterpolation` checks it: there is a comment, and what is before
/// it is blank by JavaScript's `trim` and gives the lexer no token.
pub fn is_comment_only(expression: &str) -> bool {
    // Without a token before it, there is no escape before it.
    let stripped = strip_comments(expression, TemplateSyntax::LATEST);
    stripped.has_comments
        && stripped
            .stripped
            .chars()
            .all(|c| matches!(c, '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}'))
}

/// A piece of text with start and end positions.
#[derive(Debug, Clone)]
pub struct InterpolationPiece {
    /// The text content.
    pub text: String,
    /// The start position in the input.
    pub start: usize,
    /// The end position in the input.
    pub end: usize,
}

/// Result of splitting interpolation from text.
///
/// This splits text like `"{{a}}  {{b}}  {{c}}"` into:
/// - `strings`: Text between interpolations
/// - `expressions`: Expression text inside `{{...}}`
/// - `offsets`: Start positions of each expression (after `{{`)
#[derive(Debug)]
pub struct SplitInterpolation {
    /// Text pieces between interpolations.
    pub strings: std::vec::Vec<InterpolationPiece>,
    /// Expression pieces inside interpolations.
    pub expressions: std::vec::Vec<InterpolationPiece>,
    /// Start positions of each expression (position of first character after `{{`).
    pub offsets: std::vec::Vec<usize>,
}

/// A high-level parser for Angular bindings that wraps the expression parser.
///
/// This provides convenient methods for parsing different types of Angular
/// template expressions: property bindings, event handlers, interpolations,
/// and template microsyntax.
pub struct BindingParser<'a> {
    allocator: &'a Allocator,
    syntax: TemplateSyntax,
    direct_pipe_references: bool,
    /// The template, or a part of it, and where that starts.
    template: (&'a str, u32),
    markers: InterpolationMarkers<'a>,
}

impl<'a> BindingParser<'a> {
    /// Creates a new binding parser, for the syntax of the latest Angular version.
    pub fn new(allocator: &'a Allocator) -> Self {
        Self::with_syntax(allocator, TemplateSyntax::LATEST)
    }

    /// Creates a new binding parser for the given syntax.
    pub fn with_syntax(allocator: &'a Allocator, syntax: TemplateSyntax) -> Self {
        Self {
            allocator,
            syntax,
            direct_pipe_references: false,
            template: ("", 0),
            markers: InterpolationMarkers::default(),
        }
    }

    /// Reads a pipe with a capitalized name as a reference to its class, as Angular does in a
    /// selectorless template.
    #[must_use]
    pub fn with_direct_pipe_references(mut self, enabled: bool) -> Self {
        self.direct_pipe_references = enabled;
        self
    }

    /// Sets the template that the texts are from: their spans are positions in it. A text can
    /// have characters where the template has HTML entities. Without it, a text is taken to be in
    /// the source as it is.
    #[must_use]
    pub fn with_template(self, template: &'a str) -> Self {
        self.with_template_at(template, 0)
    }

    /// The same for a part of the source that starts at `start`, such as a string: a text can also
    /// have characters where the source has escape sequences.
    #[must_use]
    pub fn with_template_at(mut self, template: &'a str, start: u32) -> Self {
        self.template = (template, start);
        self
    }

    /// Sets what starts and ends an interpolation.
    #[must_use]
    pub fn with_interpolation(mut self, markers: InterpolationMarkers<'a>) -> Self {
        self.markers = markers;
        self
    }

    /// What starts and ends an interpolation.
    pub(crate) fn interpolation(&self) -> InterpolationMarkers<'a> {
        self.markers
    }

    /// The template from an offset on.
    fn template_from(&self, offset: u32) -> &'a str {
        let (template, start) = self.template;
        let index = offset.checked_sub(start);
        index.and_then(|index| template.get(index as usize..)).unwrap_or_default()
    }

    /// The syntax this parser reads.
    pub(crate) fn syntax(&self) -> TemplateSyntax {
        self.syntax
    }

    fn parser(&self, value: &'a str, span: Span) -> Parser<'a> {
        // Set in place: a `Parser` is large, and a method that takes and returns it moves it.
        let mut parser = Parser::with_syntax(self.allocator, value, span.start, self.syntax);
        parser.set_template(self.template_from(span.start));
        parser.set_direct_pipe_references(self.direct_pipe_references);
        parser.set_interpolation(self.markers);
        parser
    }

    /// Parses a property binding expression.
    ///
    /// Used for `[property]="expression"` and `bind-property="expression"`.
    ///
    /// # Arguments
    /// * `value` - The binding expression text (without the attribute delimiters)
    /// * `span` - The source span for error reporting
    ///
    /// # Returns
    /// The parsed expression and any errors.
    pub fn parse_binding(&self, value: &'a str, span: Span) -> ParseResult<'a> {
        self.parser(value, span).parse_simple_binding()
    }

    /// Parses an ICU's switch value as Angular's `parseInterpolationExpression`: unlike
    /// `parse_binding`, `{{ }}` in it is not reported.
    pub fn parse_interpolation_expression(&self, value: &'a str, span: Span) -> ParseResult<'a> {
        self.parser(value, span).parse_interpolation_expression()
    }

    /// Parses one expression of an interpolation as `parse_binding` does. The text with the
    /// interpolation is at `text_start`, and the expression `interpolation_start` bytes after it
    /// (just past the `{{`). `interpolation_offset` is the same in UTF-16 units: Angular's
    /// `offset`, which some error locations use. If the interpolation has no token, `error_input`
    /// is the whole text, which errors print instead of `value`, and its length: that of the text
    /// in the template which has as many UTF-16 units from the start of the expression.
    pub fn parse_interpolation_part(
        &self,
        value: &'a str,
        text_start: u32,
        interpolation_start: u32,
        interpolation_offset: usize,
        error_input: Option<(&'a str, u32)>,
    ) -> ParseResult<'a> {
        let text = self.template_from(text_start);
        let mut parser = self.parser(value, Span::empty(text_start + interpolation_start));
        parser.set_error_input(error_input);
        parser.set_interpolation_offset(text, interpolation_start, interpolation_offset);
        parser.parse_simple_binding()
    }

    /// Parses an event handler expression.
    ///
    /// Used for `(event)="handler($event)"` and `on-event="handler($event)"`.
    /// Event handlers can contain statement chains (separated by `;`).
    ///
    /// # Arguments
    /// * `value` - The handler expression text
    /// * `span` - The source span for error reporting
    ///
    /// # Returns
    /// The parsed expression and any errors.
    pub fn parse_event(&self, value: &'a str, span: Span) -> ParseResult<'a> {
        self.parser(value, span).parse_action()
    }

    /// Parses an interpolation expression.
    ///
    /// Used for `{{ expression }}` within text nodes.
    ///
    /// # Arguments
    /// * `value` - The full text containing interpolations
    /// * `span` - The source span for error reporting
    /// * `start_delimiter` - The interpolation start marker (usually `{{`)
    /// * `end_delimiter` - The interpolation end marker (usually `}}`)
    /// * `interpolation_spans` - The template spans of the interpolations, if known
    ///   (from the interpolation tokens), where their expressions' errors are placed
    ///
    /// # Returns
    /// The parsed interpolation expression, or None if no interpolations found.
    pub fn parse_interpolation(
        &self,
        value: &'a str,
        span: Span,
        start_delimiter: &str,
        end_delimiter: &str,
        interpolation_spans: std::vec::Vec<Span>,
    ) -> Option<ParseResult<'a>> {
        // Use for_interpolation to avoid tokenizing the full input including
        // literal text like "/ " before interpolations.
        let mut parser = Parser::for_interpolation(self.allocator, value, span.start, self.syntax);
        parser.set_direct_pipe_references(self.direct_pipe_references);
        parser.set_interpolation(self.markers);
        parser
            .with_interpolation_spans(interpolation_spans)
            .parse_interpolation(start_delimiter, end_delimiter)
    }

    /// Parses an interpolation with this parser's markers as Angular does with no
    /// interpolation tokens (an ICU placeholder's text): every error is left at the
    /// whole text, and the expressions' errors print the whole text as their input.
    pub fn parse_interpolation_without_tokens(
        &self,
        value: &'a str,
        span: Span,
    ) -> Option<ParseResult<'a>> {
        self.parse_default_interpolation(value, span, std::vec::Vec::new())
    }

    /// Parses an interpolation with this parser's markers (`{{` and `}}` by default).
    pub fn parse_default_interpolation(
        &self,
        value: &'a str,
        span: Span,
        interpolation_spans: std::vec::Vec<Span>,
    ) -> Option<ParseResult<'a>> {
        let InterpolationMarkers { start, end } = self.markers;
        self.parse_interpolation(value, span, start, end, interpolation_spans)
    }

    /// Extracts the expression from a parse result.
    ///
    /// Returns the AST expression, ignoring any parse errors.
    /// This is useful when you want to continue compilation even with errors.
    pub fn extract_expression(result: ParseResult<'a>) -> AngularExpression<'a> {
        result.ast
    }

    /// Parses template bindings (microsyntax) like `*ngFor="let item of items"`.
    ///
    /// # Arguments
    /// * `template_key` - The directive name (e.g., "ngFor", "ngIf")
    /// * `template_value` - The microsyntax expression (e.g., "let item of items")
    /// * `key_span` - The span of the directive name
    /// * `value_span` - The span of the expression
    ///
    /// # Returns
    /// The parsed template bindings.
    ///
    /// # Examples
    /// ```text
    /// *ngFor="let item of items; let i = index; trackBy: trackByFn"
    /// *ngIf="condition | async as result"
    /// ```
    pub fn parse_template_bindings(
        &self,
        template_key: &'a str,
        template_value: &'a str,
        key_span: Span,
        value_span: Span,
    ) -> TemplateBindingParseResult<'a> {
        let mut parser = Parser::for_template_bindings(
            self.allocator,
            template_value,
            value_span.start,
            self.syntax,
        );
        parser.set_template(self.template_from(value_span.start));
        parser.set_direct_pipe_references(self.direct_pipe_references);
        let key_identifier = TemplateBindingIdentifier {
            source: Ident::from(template_key),
            span: AbsoluteSourceSpan::new(key_span.start, key_span.end),
        };
        parser.parse_template_bindings(key_identifier)
    }
}

#[cfg(test)]
mod tests {
    use super::{TemplateSyntax, find_comment_start};

    /// Same results as Angular's `_commentStart`, as byte offsets.
    #[test]
    fn find_comment_start_skips_escaped_chars() {
        for (input, expected) in [
            ("a // b", Some(2)),
            ("'a // b'", None),
            (r"/\//", None),
            (r"'\'//'", None),
            (r"a\\//b", Some(3)),
            (r"p.replace(/^\//, '') // c", Some(21)),
            ("\\", None),
            ("\\é//", Some(3)),
        ] {
            assert_eq!(find_comment_start(input, TemplateSyntax::LATEST), expected, "{input}");
        }
    }

    /// The same of `@angular/compiler` 22.2.3.
    #[test]
    fn find_comment_start_reads_an_escaped_quote_before_v22_2_4() {
        let syntax = TemplateSyntax { escapes_before_comments: false, ..TemplateSyntax::LATEST };
        for (input, expected) in [
            ("a // b", Some(2)),
            (r"/\//", Some(2)),
            (r"'\'//'", Some(3)),
            (r"'\'' // c", None),
            (r"'a\\' // c", Some(6)),
        ] {
            assert_eq!(find_comment_start(input, syntax), expected, "{input}");
        }
    }
}
