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
    markers: InterpolationMarkers<'a>,
}

impl<'a> BindingParser<'a> {
    /// Creates a new binding parser, for the syntax of the latest Angular version.
    pub fn new(allocator: &'a Allocator) -> Self {
        Self::with_syntax(allocator, TemplateSyntax::LATEST)
    }

    /// Creates a new binding parser for the given syntax.
    pub fn with_syntax(allocator: &'a Allocator, syntax: TemplateSyntax) -> Self {
        Self { allocator, syntax, markers: InterpolationMarkers::default() }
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

    /// The syntax this parser reads.
    pub(crate) fn syntax(&self) -> TemplateSyntax {
        self.syntax
    }

    fn parser(&self, value: &'a str, span: Span) -> Parser<'a> {
        Parser::with_syntax(self.allocator, value, span.start, self.syntax)
            .with_interpolation(self.markers)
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

    /// Parses one expression of an interpolation as `parse_binding` does, with Angular's
    /// `offset` of the expression in the template text (the UTF-16 index just past its
    /// `{{`), which some error locations use. Errors print `error_input`, if any,
    /// instead of `value`.
    pub fn parse_interpolation_part(
        &self,
        value: &'a str,
        span: Span,
        interpolation_offset: usize,
        error_input: Option<&'a str>,
    ) -> ParseResult<'a> {
        self.parser(value, span)
            .with_error_input(error_input)
            .with_interpolation_offset(interpolation_offset)
            .parse_simple_binding()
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
        let parser = Parser::for_interpolation(self.allocator, value, span.start, self.syntax)
            .with_interpolation(self.markers)
            .with_interpolation_spans(interpolation_spans);
        parser.parse_interpolation(start_delimiter, end_delimiter)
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
        let parser = Parser::for_template_bindings(
            self.allocator,
            template_value,
            value_span.start,
            self.syntax,
        );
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
