//! Angular expression parser.
//!
//! Parses Angular binding expressions using the tokens from the lexer.
//!
//! Ported from Angular's `expression_parser/parser.ts`.

use oxc_allocator::{Allocator, Box, FromIn, Vec};
use oxc_str::Ident;

use crate::ast::expression::{
    ASTWithSource, AbsoluteSourceSpan, AngularExpression, ArrowFunction, ArrowFunctionParameter,
    Binary, BinaryOperator, BindingPipe, BindingPipeType, Call, Chain, Conditional, EmptyExpr,
    ExpressionBinding, ImplicitReceiver, Interpolation, KeyedRead, LiteralArray, LiteralMap,
    LiteralMapKey, LiteralMapPropertyKey, LiteralMapSpreadKey, LiteralPrimitive, LiteralValue,
    NonNullAssert, ParenthesizedExpression, ParseSpan, PrefixNot, PropertyRead,
    RegularExpressionLiteral, SafeCall, SafeKeyedRead, SafePropertyRead, SpreadElement,
    TaggedTemplateLiteral, TemplateBinding, TemplateBindingIdentifier, TemplateLiteral,
    TemplateLiteralElement, ThisReceiver, TypeofExpression, Unary, UnaryOperator, VariableBinding,
    VoidExpression,
};
use crate::util::ParseError;

use super::lexer::{Lexer, Token};
use super::{TemplateBindingParseResult, is_comment_only, strip_comments};
use crate::parser::{MAX_CALL_STACK_ERROR, depth_limit_reached, depth_limits};

/// Angular's error for an interpolation with a blank expression (`{{ }}`), raised by
/// `splitInterpolation`; `column` is the offset of the `{{` in `input`.
pub fn blank_interpolation_error(column: usize, input: &str) -> String {
    format!(
        "Blank expressions are not allowed in interpolated strings at column {column} in [{input}]"
    )
}

/// Angular's error for an interpolation whose expression is only a comment
/// (`{{ // c }}`), raised by `parseInterpolation`; `column` is the offset of the `{{`
/// in `input`.
pub fn comment_only_interpolation_error(column: usize, input: &str) -> String {
    format!(
        "Interpolation expression cannot only contain a comment at column {column} in [{input}]"
    )
}

/// Helper to capitalize the first character of a string.
fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
    }
}

/// Result of parsing an expression.
pub struct ParseResult<'a> {
    /// The parsed expression.
    pub ast: AngularExpression<'a>,
    /// Parsing errors.
    pub errors: std::vec::Vec<ParseError>,
}

/// Parsing context flags for error recovery.
///
/// These flags indicate what context we're in, which affects
/// what tokens are considered recovery points.
#[derive(Clone, Copy, Default)]
struct ParseContextFlags(u8);

impl ParseContextFlags {
    /// No special context.
    const NONE: Self = Self(0);
    /// In a writable context where assignment is possible.
    /// This allows `=` to be a recovery point.
    const WRITABLE: Self = Self(1);

    fn contains(self, other: Self) -> bool {
        (self.0 & other.0) != 0
    }
}

impl std::ops::BitOr for ParseContextFlags {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl std::ops::BitOrAssign for ParseContextFlags {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl std::ops::BitXorAssign for ParseContextFlags {
    fn bitxor_assign(&mut self, rhs: Self) {
        self.0 ^= rhs.0;
    }
}

/// Angular expression parser.
pub struct Parser<'a> {
    /// The allocator.
    allocator: &'a Allocator,
    /// The tokens to parse.
    tokens: std::vec::Vec<Token<'a>>,
    /// Current token index.
    index: usize,
    /// The source text (original, before comment stripping).
    source: &'a str,
    /// Parsing errors.
    errors: std::vec::Vec<ParseError>,
    /// Absolute offset in the template.
    absolute_offset: u32,
    /// Count of expected right parentheses for error recovery.
    rparens_expected: u32,
    /// Count of expected right brackets for error recovery.
    rbrackets_expected: u32,
    /// Count of expected right braces for error recovery.
    rbraces_expected: u32,
    /// Current parsing context for error recovery.
    context: ParseContextFlags,
    /// Whether we're in action mode (event handlers, where assignments are allowed).
    action_mode: bool,
    /// The template spans of the interpolations (`{{ }}`) `parse_interpolation` finds,
    /// in order, where Angular reports their expressions' errors.
    interpolation_spans: std::vec::Vec<oxc_span::Span>,
    /// For an interpolation's expression, the UTF-16 index just past its `{{` in the
    /// text: Angular's `offset`, which its "Expected identifier for property access"
    /// location adds to a span end. 0 elsewhere.
    interpolation_offset: usize,
    /// The input that error messages print, when it is not `source`: for an expression
    /// of an interpolation without a token, Angular prints the whole text.
    error_input: Option<&'a str>,
    /// How deep an expression may nest: `MAX_EXPRESSION_DEPTH`, or the lower limit
    /// of `with_depth_limits`.
    max_depth: usize,
    /// How many levels `nested` has entered: the parser's own recursion depth.
    nesting: usize,
    /// Set when the expression nests deeper than `max_depth`: the rest of the input
    /// is skipped and the parse reports only `MAX_CALL_STACK_ERROR`.
    too_deep: bool,
}

impl<'a> Parser<'a> {
    /// Creates a new parser.
    pub fn new(allocator: &'a Allocator, source: &'a str) -> Self {
        // Strip comments from the source before tokenizing. The stripped source is a prefix
        // of `source`, so it is borrowed rather than copied.
        // The lexer's errors are error tokens, reported when the parser reaches them.
        let lexer = Lexer::new(allocator, strip_comments(source).stripped);
        let tokens = lexer.tokenize();

        Self {
            allocator,
            tokens,
            index: 0,
            source,
            errors: std::vec::Vec::new(),
            absolute_offset: 0,
            rparens_expected: 0,
            rbrackets_expected: 0,
            rbraces_expected: 0,
            context: ParseContextFlags::NONE,
            action_mode: false,
            interpolation_spans: std::vec::Vec::new(),
            interpolation_offset: 0,
            error_input: None,
            max_depth: depth_limits().expression,
            nesting: 0,
            too_deep: false,
        }
    }

    /// Creates a new parser with absolute offset.
    pub fn with_offset(allocator: &'a Allocator, source: &'a str, offset: u32) -> Self {
        let mut parser = Self::new(allocator, source);
        parser.absolute_offset = offset;
        parser
    }

    /// Creates a parser for interpolation parsing without tokenizing.
    ///
    /// Interpolation parsing doesn't need tokenization of the full input because
    /// it manually splits the text to find `{{` and `}}` boundaries, then creates
    /// sub-parsers for each expression part.
    pub fn for_interpolation(allocator: &'a Allocator, source: &'a str, offset: u32) -> Self {
        Self {
            allocator,
            tokens: std::vec::Vec::new(),
            index: 0,
            source,
            errors: std::vec::Vec::new(),
            absolute_offset: offset,
            rparens_expected: 0,
            rbrackets_expected: 0,
            rbraces_expected: 0,
            context: ParseContextFlags::NONE,
            action_mode: false,
            interpolation_spans: std::vec::Vec::new(),
            interpolation_offset: 0,
            error_input: None,
            max_depth: depth_limits().expression,
            nesting: 0,
            too_deep: false,
        }
    }

    /// Sets the template spans of the interpolations in the input (the interpolation
    /// tokens'), so that `parse_interpolation` reports an expression's errors at its
    /// `{{ }}`, as Angular does when given the tokens. The errors of an expression that
    /// has none print the whole input.
    #[must_use]
    pub fn with_interpolation_spans(mut self, spans: std::vec::Vec<oxc_span::Span>) -> Self {
        self.interpolation_spans = spans;
        self
    }

    /// Sets the input that error messages print, with columns still counted in `source`.
    #[must_use]
    pub fn with_error_input(mut self, input: Option<&'a str>) -> Self {
        self.error_input = input;
        self
    }

    /// The input error messages print.
    fn error_input(&self) -> &'a str {
        self.error_input.unwrap_or(self.source)
    }

    /// Checks for interpolation syntax (`{{` and `}}`) in the input.
    ///
    /// If found, adds an error: "Got interpolation ({{}}) where expression was expected".
    /// This is called for binding expressions where interpolation is not allowed.
    fn check_no_interpolation(&mut self) {
        let bytes = self.source.as_bytes();
        let mut outer_quote: Option<u8> = None;
        let mut start_index: Option<usize> = None;
        let mut escape_count = 0;

        for i in 0..self.source.len() {
            let ch = bytes[i];

            // Track escape sequences
            if ch == b'\\' {
                escape_count += 1;
                continue;
            }

            // Track quote state (respecting escapes)
            if (ch == b'\'' || ch == b'"' || ch == b'`')
                && (outer_quote.is_none() || outer_quote == Some(ch))
                && escape_count % 2 == 0
            {
                if outer_quote == Some(ch) {
                    outer_quote = None;
                } else {
                    outer_quote = Some(ch);
                }
                escape_count = 0;
                continue;
            }

            escape_count = 0;

            // Only check for {{ and }} outside of quotes
            if outer_quote.is_some() {
                continue;
            }

            if start_index.is_none() {
                // Look for {{
                if i + 1 < self.source.len() && ch == b'{' && bytes[i + 1] == b'{' {
                    start_index = Some(i);
                }
            } else if let Some(idx) = start_index {
                // Look for }}
                if i + 1 < self.source.len() && ch == b'}' && bytes[i + 1] == b'}' {
                    // Found complete interpolation
                    // Note: {{{{ and }}}} are needed to produce literal {{ and }} in format!
                    // Angular reports this only for an input that starts with `{{`
                    // (so always at column 0); ours also reports a later `{{ }}`.
                    let error_msg = format!(
                        "Got interpolation ({{{{}}}}) where expression was expected at column {} in [{}]",
                        self.utf16_index(idx),
                        self.source
                    );
                    self.errors.push(ParseError::new(Default::default(), error_msg));
                    return;
                }
            }
        }
    }

    /// Parses a simple binding expression.
    ///
    /// This parses the full expression including pipes. For host bindings
    /// where pipes are not allowed, use `SimpleExpressionChecker::check()`
    /// to validate the result.
    pub fn parse_simple_binding(mut self) -> ParseResult<'a> {
        // Check for interpolation syntax which is not allowed in bindings
        self.check_no_interpolation();
        // Angular parses a binding as a chain too, and reports each `;`.
        let ast = self.parse_chain();
        self.finish(ast)
    }

    /// Parses an expression as Angular's `parseInterpolationExpression` (an ICU's switch
    /// value): a chain, with no check for `{{ }}` in it.
    pub fn parse_interpolation_expression(mut self) -> ParseResult<'a> {
        let ast = self.parse_chain();
        self.finish(ast)
    }

    /// The result of a parse: the expression and its errors, or, for an expression
    /// nested deeper than `max_depth`, the result of Angular's binding
    /// parser for a parse that overflows the stack: an `'ERROR'` literal and only
    /// `MAX_CALL_STACK_ERROR`, at the binding.
    fn finish(self, ast: AngularExpression<'a>) -> ParseResult<'a> {
        if self.too_deep || self.depth_exceeds_limit(&ast) {
            return self.too_deep_result();
        }
        ParseResult { ast, errors: self.errors }
    }

    /// Whether `ast` nests deeper than `max_depth`. Every node with children
    /// consumes a token of its own, so an expression of few tokens is not walked.
    fn depth_exceeds_limit(&self, ast: &AngularExpression<'a>) -> bool {
        let exceeds =
            self.tokens.len() * 2 + 2 > self.max_depth && ast.depth_exceeds(self.max_depth);
        if exceeds {
            depth_limit_reached();
        }
        exceeds
    }

    /// See `finish`.
    fn too_deep_result(&self) -> ParseResult<'a> {
        let ast = self.wrap_literal_primitive(Some("ERROR"), "", self.absolute_offset).ast;
        let error = ParseError::new(crate::util::ParseSourceSpan::default(), MAX_CALL_STACK_ERROR);
        ParseResult { ast, errors: vec![error] }
    }

    /// Sets Angular's `offset` of an interpolation's expression (the UTF-16 index just
    /// past its `{{` in the template text), which the "Expected identifier for property
    /// access" location adds to a span end.
    #[must_use]
    pub fn with_interpolation_offset(mut self, offset: usize) -> Self {
        self.interpolation_offset = offset;
        self
    }

    /// Parses an event handler expression (allows assignment).
    ///
    /// In action mode, assignments like `a = b`, `obj.prop = value`, and `arr[i] = value`
    /// are allowed, as well as compound assignments like `+=`, `-=`, `||=`, etc.
    pub fn parse_action(mut self) -> ParseResult<'a> {
        // Check for interpolation syntax which is not allowed in actions
        self.check_no_interpolation();
        self.action_mode = true;
        let ast = self.parse_chain();
        self.finish(ast)
    }

    /// Wraps a literal primitive value in an AST.
    ///
    /// This is used for creating AST nodes for literal attribute values
    /// without parsing them as expressions.
    pub fn wrap_literal_primitive(
        &self,
        input: Option<&'a str>,
        location: &'a str,
        absolute_offset: u32,
    ) -> ASTWithSource<'a> {
        let len = input.map(|s| s.len() as u32).unwrap_or(0);
        let span = ParseSpan::new(0, len);
        let source_span = span.to_absolute(absolute_offset);

        let value = match input {
            Some(s) => LiteralValue::String(Ident::from_in(s, &self.allocator)),
            None => LiteralValue::Null,
        };

        let literal = LiteralPrimitive { span, source_span, value };
        let ast = AngularExpression::LiteralPrimitive(Box::new_in(literal, &self.allocator));

        ASTWithSource {
            ast,
            source: input.map(|s| Ident::from_in(s, &self.allocator)),
            location: Ident::from_in(location, &self.allocator),
            absolute_offset,
        }
    }

    /// Splits an input string into interpolation parts.
    ///
    /// This method extracts text pieces and expression pieces from a string
    /// containing interpolations like `"{{a}}  {{b}}  {{c}}"`.
    ///
    /// # Arguments
    /// * `input` - The input string to split
    /// * `interp_start` - The interpolation start marker (usually `{{`)
    /// * `interp_end` - The interpolation end marker (usually `}}`)
    ///
    /// # Returns
    /// A `SplitInterpolation` containing strings, expressions, and offsets.
    pub fn split_interpolation(
        input: &str,
        interp_start: &str,
        interp_end: &str,
    ) -> super::SplitInterpolation {
        let mut strings = std::vec::Vec::new();
        let mut expressions = std::vec::Vec::new();
        let mut offsets = std::vec::Vec::new();

        let mut i = 0;
        let mut at_interpolation = false;
        let mut extend_last_string = false;

        while i < input.len() {
            if !at_interpolation {
                // Parse until starting {{
                let start = i;
                match input[i..].find(interp_start) {
                    Some(pos) => i += pos,
                    None => i = input.len(),
                }
                let text = input[start..i].to_string();
                strings.push(super::InterpolationPiece { text, start, end: i });
                at_interpolation = true;
            } else {
                // Parse from starting {{ to ending }}
                let full_start = i;
                let expr_start = full_start + interp_start.len();

                // Find the end of the interpolation
                match Self::get_interpolation_end_index(input, interp_end, expr_start) {
                    Some(expr_end) => {
                        let full_end = expr_end + interp_end.len();
                        let text = input[expr_start..expr_end].to_string();
                        expressions.push(super::InterpolationPiece {
                            text,
                            start: full_start,
                            end: full_end,
                        });
                        offsets.push(expr_start);
                        i = full_end;
                        at_interpolation = false;
                    }
                    None => {
                        // Could not find the end of the interpolation
                        at_interpolation = false;
                        extend_last_string = true;
                        break;
                    }
                }
            }
        }

        // Handle remaining content
        if !at_interpolation {
            if extend_last_string {
                if let Some(piece) = strings.last_mut() {
                    piece.text.push_str(&input[i..]);
                    piece.end = input.len();
                }
            } else {
                strings.push(super::InterpolationPiece {
                    text: input[i..].to_string(),
                    start: i,
                    end: input.len(),
                });
            }
        }

        super::SplitInterpolation { strings, expressions, offsets }
    }

    /// Finds the end of an interpolation expression.
    ///
    /// Looks for `interp_end` (e.g., `}}`) starting from `start` position,
    /// while handling quoted content.
    fn get_interpolation_end_index(input: &str, interp_end: &str, start: usize) -> Option<usize> {
        let mut current_quote: Option<char> = None;
        let chars: std::vec::Vec<char> = input.chars().collect();
        let mut i = start;

        while i < chars.len() {
            let char = chars[i];

            // Handle quote state
            if current_quote.is_none() {
                // Check for start of interpolation end marker
                if input[i..].starts_with(interp_end) {
                    return Some(i);
                }

                // Check for comment start - skip to end marker
                if input[i..].starts_with("//") {
                    return input[i..].find(interp_end).map(|pos| i + pos);
                }

                // Check for quotes
                if char == '\'' || char == '"' || char == '`' {
                    current_quote = Some(char);
                }
            } else if Some(char) == current_quote {
                // Check if this quote is escaped
                let mut escape_count = 0;
                let mut j = i;
                while j > start && chars[j - 1] == '\\' {
                    escape_count += 1;
                    j -= 1;
                }
                // If even number of escapes, the quote closes
                if escape_count % 2 == 0 {
                    current_quote = None;
                }
            }

            i += 1;
        }

        None
    }

    /// Parses template bindings (microsyntax).
    ///
    /// Handles expressions like:
    /// - `*ngFor="let item of items; let i = index; trackBy: trackByFn"`
    /// - `*ngIf="condition | async as result"`
    ///
    /// The `template_key` is the directive name (e.g., `ngFor`, `ngIf`).
    pub fn parse_template_bindings(
        mut self,
        template_key: TemplateBindingIdentifier<'a>,
    ) -> TemplateBindingParseResult<'a> {
        let mut bindings = Vec::new_in(&self.allocator);
        let mut errors = std::vec::Vec::new();
        let warnings = std::vec::Vec::new();

        // Angular sends the template key through `parseDirectiveKeywordBindings`, which
        // first takes an optional `:` (`*ngIf=": a"` binds `ngIf` to `a`).
        self.optional_character(':');

        // First, check if we start with `let` keyword. Angular's `getDirectiveBoundTarget`
        // gives no value before `let` or `as` (`*ngIf="as x"`).
        if self.peek_keyword_let() || self.peek_keyword_as() {
            // `*ngFor="let item..."` - create expression binding with null value for directive
            let key = self.make_template_binding_identifier(
                &template_key.source,
                template_key.span.start,
                template_key.span.end,
            );
            if self.peek_keyword_as() {
                let source_end = self.absolute_offset + self.input_index();
                let source_span = AbsoluteSourceSpan::new(template_key.span.start, source_end);
                bindings.push(TemplateBinding::Expression(ExpressionBinding {
                    source_span,
                    key,
                    value: None,
                }));
                self.advance();
                if let Some(binding) = self.parse_as_binding(
                    &template_key.source,
                    template_key.span.start,
                    template_key.span,
                ) {
                    bindings.push(binding);
                }
            } else {
                let expr_binding =
                    ExpressionBinding { source_span: template_key.span, key, value: None };
                bindings.push(TemplateBinding::Expression(expr_binding));
            }
        } else {
            // Parse the primary expression (e.g., `condition` in `*ngIf="condition"`)
            let start = self.peek().map(|t| t.index).unwrap_or(0);
            // As Angular's `getDirectiveBoundTarget`, there is no value at the end, also
            // after a leading `:` (`*ngIf=":"`).
            let value = if self.at_end() { None } else { Some(self.parse_pipe()) };
            // Value source is just the expression (up to current_end_index)
            let value_end = self.current_end_index();
            // Source span extends to start of next token (includes trailing whitespace)
            let source_end = self.peek().map(|t| t.index).unwrap_or(self.source.len() as u32);

            // A value that fails to parse can end before it starts (`*ngIf=": ;"`).
            let value_source = match value {
                Some(_) => {
                    &self.source[start.min(value_end) as usize..start.max(value_end) as usize]
                }
                None => "",
            };

            let key = self.make_template_binding_identifier(
                &template_key.source,
                template_key.span.start,
                template_key.span.end,
            );
            let source_span =
                AbsoluteSourceSpan::new(template_key.span.start, self.absolute_offset + source_end);

            // Angular expects None for empty values (e.g., `*a=""`)
            let expr_value = match value {
                Some(ast) if !value_source.is_empty() => Some(ASTWithSource {
                    ast,
                    source: Some(Ident::from_in(value_source, &self.allocator)),
                    location: Ident::from_in("", &self.allocator),
                    absolute_offset: self.absolute_offset + start,
                }),
                _ => None,
            };

            let expr_binding = ExpressionBinding { source_span, key, value: expr_value };
            bindings.push(TemplateBinding::Expression(expr_binding));

            // Check for `as` binding after the primary expression (e.g., `*ngIf="cond | async as result"`)
            if self.optional_keyword("as") {
                let as_binding = self.parse_as_binding(
                    &template_key.source,
                    template_key.span.start,
                    template_key.span,
                );
                if let Some(binding) = as_binding {
                    bindings.push(binding);
                }
            }
        }

        // Now process remaining bindings
        loop {
            // Check for statement terminator
            self.consume_statement_terminator();

            if self.at_end() {
                break;
            }
            let index = self.index;

            // Check for `as` binding (e.g., `*ngIf="cond | async as result"`)
            // This is handled inside parseDirectiveKeywordBindings

            // Check for `let` keyword
            if self.peek_keyword_let() {
                let let_binding = self.parse_let_binding(&template_key.source);
                if let Some(binding) = let_binding {
                    bindings.push(binding);
                }
                continue;
            }

            // Parse directive keyword binding (e.g., `of items`, `trackBy: func`)
            let keyword_bindings = self.parse_directive_keyword_bindings(&template_key.source);
            for binding in keyword_bindings {
                bindings.push(binding);
            }
            // Every binding reads a token or reports and skips one; this only guards
            // against a loop that does neither.
            if self.index == index {
                break;
            }
        }

        // Angular's binding parser keeps no binding of a parse that overflows the stack.
        let too_deep = self.too_deep
            || bindings.iter().any(|binding| match binding {
                TemplateBinding::Expression(ExpressionBinding { value: Some(value), .. }) => {
                    self.depth_exceeds_limit(&value.ast)
                }
                _ => false,
            });
        if too_deep {
            bindings.clear();
            errors.push(MAX_CALL_STACK_ERROR.to_string());
            return TemplateBindingParseResult { bindings, errors, warnings };
        }

        // Collect any parse errors
        for err in &self.errors {
            errors.push(err.msg.clone());
        }

        TemplateBindingParseResult { bindings, errors, warnings }
    }

    // ========================================================================
    // Template binding helpers
    // ========================================================================

    /// Checks if the current token is the `let` keyword.
    fn peek_keyword_let(&self) -> bool {
        self.peek().map(|t| t.is_keyword_value("let")).unwrap_or(false)
    }

    /// Checks if the current token is the `as` keyword.
    fn peek_keyword_as(&self) -> bool {
        self.peek().is_some_and(|t| t.is_keyword_value("as"))
    }

    /// Creates a `TemplateBindingIdentifier`.
    fn make_template_binding_identifier(
        &self,
        source: &str,
        start: u32,
        end: u32,
    ) -> TemplateBindingIdentifier<'a> {
        TemplateBindingIdentifier {
            source: Ident::from_in(source, &self.allocator),
            span: AbsoluteSourceSpan::new(start, end),
        }
    }

    /// Consumes a statement terminator (`;` or `,`).
    fn consume_statement_terminator(&mut self) -> bool {
        self.optional_character(';') || self.optional_character(',')
    }

    /// Parses a `let` binding: `let item` or `let i = index`.
    fn parse_let_binding(&mut self, _template_key: &str) -> Option<TemplateBinding<'a>> {
        // Record the position of 'let' keyword before consuming it
        let let_token = self.peek()?.clone();
        let let_start = self.absolute_offset + let_token.index;

        // Consume `let` keyword
        if !self.optional_keyword("let") {
            return None;
        }

        // Get variable name (Angular's `expectTemplateBindingKey`)
        let key_token = self.expect_identifier_or_keyword_or_string()?;
        let key_start = self.absolute_offset + key_token.index;
        let key_end = self.absolute_offset + key_token.end;
        let key_source = key_token.str_value;

        let key = self.make_template_binding_identifier(key_source.as_str(), key_start, key_end);

        // Check for `=` (e.g., `let i = index`)
        let (value, source_end) = if self.optional_operator("=") {
            let value_token = self.expect_identifier_or_keyword_or_string()?;
            let value_start = self.absolute_offset + value_token.index;
            let value_end = self.absolute_offset + value_token.end;

            // Use the value as-is (e.g., `let i = index` -> value is "index")
            let value_source = value_token.str_value.as_str();
            // Source span extends to include the value
            (
                Some(self.make_template_binding_identifier(value_source, value_start, value_end)),
                value_end,
            )
        } else {
            // For bare `let item`, Angular expects no value (None)
            // Source span includes trailing space after the variable name
            (None, key_end + 1)
        };

        // Source span starts from 'let' keyword
        let source_span = AbsoluteSourceSpan::new(let_start, source_end);
        Some(TemplateBinding::Variable(VariableBinding { source_span, key, value }))
    }

    /// Parses directive keyword bindings: `of items`, `trackBy: func`.
    ///
    /// Per TypeScript's parser, we need to check for `as` binding BEFORE transforming
    /// the keyword to the full key. For example:
    /// - `first as isFirst` -> value is `first`, NOT `ngForFirst`
    /// - `index as i` -> value is `index`, NOT `ngForIndex`
    ///
    /// The context object (NgForOfContext) has properties like `first`, `last`, `index`,
    /// not `ngForFirst`, `ngForLast`, `ngForIndex`.
    fn parse_directive_keyword_bindings(
        &mut self,
        template_key: &str,
    ) -> std::vec::Vec<TemplateBinding<'a>> {
        let mut result = std::vec::Vec::new();

        // Get the keyword (e.g., `of`, `trackBy`, `first`, `index`). As Angular's
        // `expectTemplateBindingKey`, a token that is none is reported (skipping ahead)
        // and the key is `''`, so the binding is named after the directive.
        let key_start = self.absolute_offset + self.input_index();
        let (keyword, keyword_start, keyword_end) =
            match self.expect_identifier_or_keyword_or_string() {
                Some(token) => (
                    token.str_value,
                    self.absolute_offset + token.index,
                    self.absolute_offset + token.end,
                ),
                None => (Ident::from_in("", self.allocator), key_start, key_start),
            };

        // Check for `as` binding BEFORE constructing the full key.
        // Per TypeScript (parser.ts lines 1369-1385):
        // - Read keyword first (`first`, `index`, etc.)
        // - If followed by `as`, this is a variable binding with the ORIGINAL keyword as value
        // - If NOT followed by `as`, transform keyword to full key (`ngForFirst`, `ngForIndex`, etc.)
        if self.optional_keyword("as") {
            // This is a `value as alias` pattern (e.g., `first as isFirst`)
            // The value should be the ORIGINAL keyword (e.g., `first`), not transformed
            let value_key_span = AbsoluteSourceSpan::new(keyword_start, keyword_end);
            // Pass the original keyword (e.g., "first"), NOT the full key (e.g., "ngForFirst")
            let as_binding = self.parse_as_binding(keyword.as_str(), keyword_start, value_key_span);
            if let Some(binding) = as_binding {
                result.push(binding);
            }
            return result;
        }

        // Consume optional `:` for directive keywords like `trackBy: func`
        self.optional_character(':');

        // Now construct the full key (e.g., `ngForOf`, `ngForTrackBy`)
        let full_key = format!("{}{}", template_key, capitalize_first(keyword.as_str()));
        let key = self.make_template_binding_identifier(&full_key, keyword_start, keyword_end);

        // Parse the value expression
        let expr_start = self.peek().map(|t| t.index).unwrap_or(0);

        // Check if there's actually an expression to parse. As Angular's
        // `getDirectiveBoundTarget`, there is none at the end or before `as` or `let`;
        // a `;` or `,` is parsed (and reported) as a missing value.
        if self.at_end() || self.peek_keyword_as() || self.peek_keyword_let() {
            // No value - `*ngIf="cond; else"` where `else` has no value
            let source_span = AbsoluteSourceSpan::new(keyword_start, keyword_end);
            result.push(TemplateBinding::Expression(ExpressionBinding {
                source_span,
                key: key.clone(),
                value: None,
            }));

            if self.optional_keyword("as") {
                let value_key_span = AbsoluteSourceSpan::new(keyword_start, keyword_end);
                if let Some(binding) =
                    self.parse_as_binding(&full_key, keyword_start, value_key_span)
                {
                    result.push(binding);
                }
            }
            return result;
        }

        let value = self.parse_pipe();
        // Value source is just the expression (up to current_end_index)
        let value_end = self.current_end_index();

        // As Angular's `parseDirectiveKeywordBindings`, an `as` right after the value is
        // read first; the `;` or `,` is consumed only when there is none, so a later
        // `as` key (`of xs; as`) is not taken for an alias.
        let has_as = self.peek_keyword_as();

        // Source span extends to start of next binding (includes trailing separator and whitespace)
        // If the next token is `;` or `,`, consume it and use the start of the following token
        let source_end = if !has_as
            && self.peek().map(|t| t.is_character(';') || t.is_character(',')).unwrap_or(false)
        {
            // Consume the separator
            self.advance();
            // Source span extends to start of next token (after separator)
            self.peek().map(|t| t.index).unwrap_or(self.source.len() as u32)
        } else {
            // No separator, source span extends to start of next token
            self.peek().map(|t| t.index).unwrap_or(self.source.len() as u32)
        };

        // A value that fails to parse ends before it starts: Angular's `substring` swaps the two.
        let value_source =
            &self.source[expr_start.min(value_end) as usize..expr_start.max(value_end) as usize];
        let ast_with_source = ASTWithSource {
            ast: value,
            source: Some(Ident::from_in(value_source, &self.allocator)),
            location: Ident::from_in("", &self.allocator),
            absolute_offset: self.absolute_offset + expr_start,
        };

        let source_span = AbsoluteSourceSpan::new(keyword_start, self.absolute_offset + source_end);
        result.push(TemplateBinding::Expression(ExpressionBinding {
            source_span,
            key,
            value: Some(ast_with_source),
        }));

        // Check for `as` binding after the expression
        if has_as {
            self.advance();
            // The value_key_span points to the keyword (e.g., "of" in "of items")
            let value_key_span = AbsoluteSourceSpan::new(keyword_start, keyword_end);
            let as_binding = self.parse_as_binding(&full_key, keyword_start, value_key_span);
            if let Some(binding) = as_binding {
                result.push(binding);
            }
        }

        result
    }

    /// Parses an `as` binding: `... as alias`.
    /// `source_span_start` is the start of the source span (directive name start).
    /// `value_key_span` is the span of the directive name for the value.
    fn parse_as_binding(
        &mut self,
        value_key: &str,
        source_span_start: u32,
        value_key_span: AbsoluteSourceSpan,
    ) -> Option<TemplateBinding<'a>> {
        // Get alias name (Angular's `expectTemplateBindingKey`)
        let alias_token = self.expect_identifier_or_keyword_or_string()?;
        let alias_start = self.absolute_offset + alias_token.index;
        let alias_end = self.absolute_offset + alias_token.end;
        let alias_source = alias_token.str_value;

        let key =
            self.make_template_binding_identifier(alias_source.as_str(), alias_start, alias_end);
        // The value's span should point to the directive name, not the alias
        let value = self.make_template_binding_identifier(
            value_key,
            value_key_span.start,
            value_key_span.end,
        );

        // Source span extends from directive name start to alias end
        let source_span = AbsoluteSourceSpan::new(source_span_start, alias_end);
        Some(TemplateBinding::Variable(VariableBinding { source_span, key, value: Some(value) }))
    }

    /// Finds the end of an interpolation, as Angular's `_getInterpolationEndIndex` does:
    /// the first `end_delimiter` outside quotes, or, after an unquoted `//`, the next
    /// `end_delimiter` anywhere. A quote preceded by an odd number of backslashes does not
    /// open or close a string (`_forEachUnquotedChar`). Returns a byte index into `input`.
    pub(crate) fn find_interpolation_end(input: &str, end_delimiter: &str) -> Option<usize> {
        let bytes = input.as_bytes();
        let mut quote: Option<u8> = None;
        let mut escapes = 0usize;
        for (i, &ch) in bytes.iter().enumerate() {
            if matches!(ch, b'\'' | b'"' | b'`')
                && quote.is_none_or(|q| q == ch)
                && escapes.is_multiple_of(2)
            {
                quote = if quote.is_none() { Some(ch) } else { None };
            } else if quote.is_none() {
                if bytes[i..].starts_with(end_delimiter.as_bytes()) {
                    return Some(i);
                }
                // `/` is ASCII, so `i` is a char boundary here.
                if bytes[i..].starts_with(b"//") {
                    return input[i..].find(end_delimiter).map(|pos| i + pos);
                }
            }
            escapes = if ch == b'\\' { escapes + 1 } else { 0 };
        }
        None
    }

    /// Parses an interpolation expression.
    pub fn parse_interpolation(
        mut self,
        start_delimiter: &str,
        end_delimiter: &str,
    ) -> Option<ParseResult<'a>> {
        // Text without a start delimiter has no interpolation.
        if !self.source.contains(start_delimiter) {
            return None;
        }

        // Find interpolation boundaries
        let start_len = start_delimiter.len();
        let end_len = end_delimiter.len();

        let mut strings = Vec::new_in(&self.allocator);
        let mut expressions = Vec::new_in(&self.allocator);

        let mut current_pos = 0;
        // Angular's `splitInterpolation` finds the blank `{{ }}`s before any expression
        // is parsed, so their errors come first.
        let mut blank_errors = std::vec::Vec::new();
        // `(byte offset, UTF-16 index)` of the last interpolation start counted.
        let mut utf16_cursor = (0usize, 0usize);

        while current_pos < self.source.len() {
            // Find next start delimiter
            if let Some(start_idx) = self.source[current_pos..].find(start_delimiter) {
                let abs_start = current_pos + start_idx;

                // Find end delimiter (respecting quotes and escapes)
                let expr_start = abs_start + start_len;
                if let Some(end_idx) =
                    Self::find_interpolation_end(&self.source[expr_start..], end_delimiter)
                {
                    // Add text before the interpolation
                    let text = &self.source[current_pos..abs_start];
                    strings.push(Ident::from_in(text, &self.allocator));

                    let expr_text = &self.source[expr_start..expr_start + end_idx];
                    // Angular's `splitInterpolation` reports `{{ }}` and still parses it
                    // (to an empty expression).
                    if expr_text.trim().is_empty() {
                        blank_errors.push(ParseError::new(
                            Default::default(),
                            blank_interpolation_error(self.utf16_index(abs_start), self.source),
                        ));
                    }
                    // Angular reports an expression that is only a comment at the whole
                    // input. It skips the expression; ours still parses it (to an empty
                    // expression), so the later expressions keep their spans.
                    if is_comment_only(expr_text) {
                        self.errors.push(ParseError::new(
                            crate::util::ParseSourceSpan::default(),
                            comment_only_interpolation_error(
                                self.utf16_index(abs_start),
                                self.source,
                            ),
                        ));
                    }

                    // Parse the expression
                    let mut expr_parser = Parser::with_offset(
                        &self.allocator,
                        expr_text,
                        self.absolute_offset + expr_start as u32,
                    );
                    // Counted on from the previous interpolation, not from the start
                    // of the text, so many interpolations stay linear.
                    utf16_cursor.1 += crate::util::lone_surrogate::utf16_len(
                        &self.source[utf16_cursor.0..expr_start],
                    );
                    utf16_cursor.0 = expr_start;
                    expr_parser.interpolation_offset = utf16_cursor.1;
                    let interpolation_span = self.interpolation_spans.get(expressions.len());
                    if interpolation_span.is_none() {
                        expr_parser.error_input = Some(self.source);
                    }
                    let result = expr_parser.parse_simple_binding();
                    // Angular reports a parse that overflows the stack at the whole
                    // text, with none of the text's other errors.
                    if result.errors.len() == 1 && result.errors[0].msg == MAX_CALL_STACK_ERROR {
                        return Some(self.too_deep_result());
                    }
                    // With the interpolation's span known, its errors are placed
                    // there: only the offsets, as the error has no file to point into.
                    let mut errors = result.errors;
                    if let Some(span) = interpolation_span {
                        for error in &mut errors {
                            error.span.start.offset = span.start;
                            error.span.full_start.offset = span.start;
                            error.span.end.offset = span.end;
                        }
                    }
                    self.errors.extend(errors);
                    expressions.push(result.ast);

                    current_pos = expr_start + end_idx + end_len;
                } else {
                    // No end delimiter found for this {{
                    // Treat the {{ and everything after as literal text
                    // by adding all remaining text to strings and exiting
                    let text = &self.source[current_pos..];
                    strings.push(Ident::from_in(text, &self.allocator));
                    break;
                }
            } else {
                // No more interpolations - add remaining text and exit
                let text = &self.source[current_pos..];
                strings.push(Ident::from_in(text, &self.allocator));
                break;
            }
        }

        // If the loop exited because current_pos >= source.len() (i.e., we consumed
        // all input including the last "}}"), we still need to add the trailing string.
        // This ensures strings.len() == expressions.len() + 1 for proper interleaving.
        if !expressions.is_empty() && strings.len() == expressions.len() {
            strings.push(Ident::from_in("", &self.allocator));
        }

        if expressions.is_empty() {
            return None;
        }

        blank_errors.append(&mut self.errors);
        self.errors = blank_errors;

        let span = ParseSpan::new(0, self.source.len() as u32);
        let source_span = span.to_absolute(self.absolute_offset);
        let interpolation = Interpolation { span, source_span, strings, expressions };
        let ast = AngularExpression::Interpolation(Box::new_in(interpolation, &self.allocator));

        Some(ParseResult { ast, errors: self.errors })
    }

    // ========================================================================
    // Token utilities
    // ========================================================================

    /// Returns the current token.
    fn peek(&self) -> Option<&Token<'a>> {
        self.tokens.get(self.index)
    }

    /// Returns the end position of the previous token.
    /// This is used for ImplicitReceiver spans which should cover the whitespace
    /// between the previous token and the current identifier.
    fn previous_end(&self) -> u32 {
        if self.index > 0 { self.tokens.get(self.index - 1).map(|t| t.end).unwrap_or(0) } else { 0 }
    }

    /// Advances to the next token.
    fn advance(&mut self) {
        if self.index < self.tokens.len() {
            self.index += 1;
        }
    }

    /// Returns true if at end of tokens.
    fn at_end(&self) -> bool {
        self.index >= self.tokens.len()
    }

    /// Returns the end position of the previous token (like Angular's currentEndIndex).
    /// This is used for calculating spans - it represents the end of what has been consumed.
    fn current_end_index(&self) -> u32 {
        if self.index > 0 {
            self.tokens[self.index - 1].end
        } else {
            // No tokens have been processed yet; return the next token's start or the length of the input
            self.peek().map(|t| t.index).unwrap_or(self.source.len() as u32)
        }
    }

    /// Creates a span, swapping start and end if necessary (like Angular's span workaround).
    /// This handles cases where an empty expression is created after advancing past tokens.
    fn make_span(&self, mut start: u32, mut end: u32) -> ParseSpan {
        if start > end {
            std::mem::swap(&mut start, &mut end);
        }
        ParseSpan::new(start, end)
    }

    /// Creates absolute span and source_span together.
    /// The spans use absolute positions (with absolute_offset added).
    fn make_absolute_spans(&self, start: u32, end: u32) -> (ParseSpan, AbsoluteSourceSpan) {
        let abs_start = self.absolute_offset + start;
        let abs_end = self.absolute_offset + end;
        let span = ParseSpan::new(abs_start, abs_end);
        let source_span = AbsoluteSourceSpan::new(abs_start, abs_end);
        (span, source_span)
    }

    /// Expects a character token, as Angular's `expectCharacter`: a missing one is
    /// reported (which skips ahead) and not looked for again.
    fn expect_character(&mut self, ch: char) -> bool {
        if self.optional_character(ch) {
            return true;
        }
        self.error(&format!("Missing expected {ch}"));
        false
    }

    /// Optionally consumes a character token.
    fn optional_character(&mut self, ch: char) -> bool {
        if let Some(token) = self.peek() {
            if token.is_character(ch) {
                self.advance();
                return true;
            }
        }
        false
    }

    /// Optionally consumes an operator token.
    fn optional_operator(&mut self, op: &str) -> bool {
        if let Some(token) = self.peek() {
            if token.is_operator(op) {
                self.advance();
                return true;
            }
        }
        false
    }

    /// Expects an operator token.
    fn expect_operator(&mut self, op: &str) {
        if let Some(token) = self.peek() {
            if token.is_operator(op) {
                self.advance();
                return;
            }
        }
        self.error(&format!("Missing expected operator {op}"));
    }

    /// Optionally consumes a keyword token.
    fn optional_keyword(&mut self, keyword: &str) -> bool {
        if let Some(token) = self.peek() {
            if token.is_keyword_value(keyword) {
                self.advance();
                return true;
            }
        }
        false
    }

    /// Records an error at the current token and skips tokens until reaching a
    /// recovery point, as Angular's `error`.
    ///
    /// See `skip()` for details on recovery points.
    fn error(&mut self, message: &str) {
        self.error_at_token(message, self.index);
    }

    /// Records an error located at the token with index `token_index` (or at the end
    /// when there is no such token), then skips from the current token, as Angular's
    /// `error(message, index)`.
    fn error_at_token(&mut self, message: &str, token_index: usize) {
        self.push_error_at_token(message, token_index);
        self.skip();
    }

    /// Records an error located at the token with index `token_index`, without
    /// skipping. Angular's message: `{message} {location} [{input}]`.
    fn push_error_at_token(&mut self, message: &str, token_index: usize) {
        let location = self.location_text(token_index);
        let error_msg = format!("{message} {location} [{}]", self.error_input());
        self.errors.push(ParseError::new(Default::default(), error_msg));
    }

    /// Angular's `getErrorLocationText`: the 1-based column of the token, counted in
    /// UTF-16 code units as in JavaScript, or the end of the expression.
    fn location_text(&self, token_index: usize) -> String {
        match self.tokens.get(token_index) {
            Some(token) => format!("at column {} in", self.token_utf16_index(token) + 1),
            None => "at the end of the expression".to_string(),
        }
    }

    /// Angular's `index` of a token: the UTF-16 index where it starts. A lexer error
    /// token carries its own (Angular's position of the error).
    fn token_utf16_index(&self, token: &Token<'_>) -> usize {
        if token.is_error() { token.error_column() } else { self.utf16_index(token.index as usize) }
    }

    /// Reports the lexer error token at `token_index`, as Angular does when its parser
    /// reaches one; `location` is the token index Angular takes the location from.
    fn push_lexer_error(&mut self, token_index: usize, location: usize) {
        if let Some(token) = self.tokens.get(token_index) {
            let message = token.str_value.to_string();
            self.push_error_at_token(&message, location);
        }
    }

    /// The UTF-16 index of the byte offset `byte` in the source, clamped to the source.
    /// A stored lone surrogate (`util::lone_surrogate`) is the one unit it stands for.
    fn utf16_index(&self, byte: usize) -> usize {
        let mut end = byte.min(self.source.len());
        while !self.source.is_char_boundary(end) {
            end -= 1;
        }
        crate::util::lone_surrogate::utf16_len(&self.source[..end])
    }

    /// `source[start..end]` with JavaScript `substring` rules (the bounds swap when
    /// `start > end` and are clamped to the source), on char boundaries.
    fn source_substring(&self, start: u32, end: u32) -> &'a str {
        let clamp = |i: u32| {
            let mut i = (i as usize).min(self.source.len());
            while !self.source.is_char_boundary(i) {
                i -= 1;
            }
            i
        };
        let (start, end) = (clamp(start.min(end)), clamp(start.max(end)));
        &self.source[start..end]
    }

    /// Where the next token starts, or the length of the source at the end.
    fn next_index_or_len(&self) -> u32 {
        self.peek()
            .map_or_else(|| u32::try_from(self.source.len()).unwrap_or(u32::MAX), |t| t.index)
    }

    /// Angular's `inputIndex`: where the next token starts, or the end of the last
    /// token at the end of the input.
    fn input_index(&self) -> u32 {
        self.peek().map_or_else(|| self.current_end_index(), |t| t.index)
    }

    /// The text of a token in a message ([`Token::message_text`]).
    fn token_text(token: &Token<'_>) -> String {
        token.message_text()
    }

    /// The text of the current token for a message (`''` at the end, as Angular's EOF).
    fn next_token_text(&self) -> String {
        self.peek().map(Self::token_text).unwrap_or_default()
    }

    /// Angular's `expectIdentifierOrKeyword`: consumes and returns an identifier or
    /// keyword token, or reports the token found (which skips ahead) and gives `None`.
    fn expect_identifier_or_keyword(&mut self) -> Option<Token<'a>> {
        self.expect_name_token(false)
    }

    /// Angular's `expectIdentifierOrKeywordOrString`: as `expect_identifier_or_keyword`,
    /// but a string is accepted too.
    fn expect_identifier_or_keyword_or_string(&mut self) -> Option<Token<'a>> {
        self.expect_name_token(true)
    }

    fn expect_name_token(&mut self, allow_string: bool) -> Option<Token<'a>> {
        let token = self.peek().cloned();
        match token {
            Some(token)
                if token.is_identifier()
                    || token.is_keyword()
                    || (allow_string && token.is_string()) =>
            {
                self.advance();
                Some(token)
            }
            Some(token) if token.is_private_identifier() => {
                // Angular spells this one without the comma before "or".
                let expected = if allow_string {
                    "expected identifier, keyword or string"
                } else {
                    "expected identifier or keyword"
                };
                self.error(&format!(
                    "Private identifiers are not supported. Unexpected private identifier: {}, {expected}",
                    token.str_value
                ));
                None
            }
            token => {
                let expected = if allow_string {
                    "expected identifier, keyword, or string"
                } else {
                    "expected identifier or keyword"
                };
                let found = match token {
                    Some(token) => format!("token {}", Self::token_text(&token)),
                    None => "end of input".to_string(),
                };
                self.error(&format!("Unexpected {found}, {expected}"));
                None
            }
        }
    }

    /// Skips tokens until reaching a recovery point.
    ///
    /// Recovery points:
    /// - Unconditional: end of input, `;`, `|`
    /// - Conditional: `)`, `]`, `}` if the corresponding counter > 0
    /// - Assignment: `=` operator in Writable context
    ///
    /// This allows error recovery to preserve more of the AST.
    /// For example, `(a.) + 1` can recover at `)` to parse the rest.
    fn skip(&mut self) {
        while self.index < self.tokens.len() {
            if let Some(token) = self.peek() {
                // Unconditional recovery points
                if token.is_character(';') || token.is_operator("|") {
                    break;
                }

                // Conditional recovery points - only stop if we're expecting this bracket
                if self.rparens_expected > 0 && token.is_character(')') {
                    break;
                }
                if self.rbrackets_expected > 0 && token.is_character(']') {
                    break;
                }
                if self.rbraces_expected > 0 && token.is_character('}') {
                    break;
                }

                // Assignment in writable context
                if self.context.contains(ParseContextFlags::WRITABLE)
                    && self.is_assignment_operator(token)
                {
                    break;
                }
            } else {
                break;
            }

            // Angular reports a lexer error it skips, located by a quirk at the token
            // whose index is the error's column.
            if let Some(token) = self.peek().filter(|token| token.is_error()) {
                let location = token.error_column();
                self.push_lexer_error(self.index, location);
            }

            self.advance();
        }
    }

    /// Checks if a token is an assignment operator.
    fn is_assignment_operator(&self, token: &Token<'_>) -> bool {
        // Single `=` and compound assignments are all operator tokens
        token.is_operator("=")
            || token.is_operator("+=")
            || token.is_operator("-=")
            || token.is_operator("*=")
            || token.is_operator("/=")
            || token.is_operator("%=")
            || token.is_operator("**=")
            || token.is_operator("&&=")
            || token.is_operator("||=")
            || token.is_operator("??=")
    }

    /// Converts an assignment operator string to a BinaryOperator.
    fn string_to_binary_operator(&self, op: &str) -> BinaryOperator {
        match op {
            "=" => BinaryOperator::Assign,
            "+=" => BinaryOperator::AddAssign,
            "-=" => BinaryOperator::SubtractAssign,
            "*=" => BinaryOperator::MultiplyAssign,
            "/=" => BinaryOperator::DivideAssign,
            "%=" => BinaryOperator::ModuloAssign,
            "**=" => BinaryOperator::PowerAssign,
            "&&=" => BinaryOperator::AndAssign,
            "||=" => BinaryOperator::OrAssign,
            "??=" => BinaryOperator::NullishCoalescingAssign,
            // Fallback (shouldn't happen if is_assignment_operator is correct)
            _ => BinaryOperator::Assign,
        }
    }

    // ========================================================================
    // Expression parsing
    // ========================================================================

    /// Parses a chain of expressions.
    fn parse_chain(&mut self) -> AngularExpression<'a> {
        let mut expressions = Vec::new_in(&self.allocator);
        let start = self.peek().map(|t| t.index).unwrap_or(0);

        // Angular's `parseChain`. Unlike Angular, an input with no tokens still
        // parses one (empty) expression, which has the same span.
        loop {
            // Use parse_pipe to allow pipes at top level
            let expr = self.parse_pipe();
            expressions.push(expr);

            // Check for semicolon (statement separator)
            if self.optional_character(';') {
                if !self.action_mode {
                    self.error("Binding expression cannot contain chained expression");
                }
                // Skip any extra semicolons
                while self.optional_character(';') {}
            } else if !self.at_end() {
                // A token left over after an expression. A token that starts no
                // expression was already reported (unquoted) by `parse_primary`.
                let error_index = self.index;
                let token = self.next_token_text();
                self.error(&format!("Unexpected token '{token}'"));
                // Skip to recover, but break if we didn't make progress
                if self.index == error_index {
                    break;
                }
            }

            if self.at_end() {
                break;
            }
        }

        if expressions.len() == 1 {
            // Safe: we just checked len() == 1, so pop() will return Some
            if let Some(expr) = expressions.pop() {
                return expr;
            }
            // Fallback: should never happen, but return an Empty expression
            let span = ParseSpan::new(start, self.peek().map(|t| t.end).unwrap_or(start));
            let source_span = span.to_absolute(self.absolute_offset);
            return AngularExpression::Empty(Box::new_in(
                EmptyExpr { span, source_span },
                &self.allocator,
            ));
        }

        let end = self.current_end_index();
        let span = ParseSpan::new(start, end);
        let source_span = span.to_absolute(self.absolute_offset);
        let chain = Chain { span, source_span, expressions };
        AngularExpression::Chain(Box::new_in(chain, &self.allocator))
    }

    /// Parses an expression.
    fn parse_expression(&mut self) -> AngularExpression<'a> {
        self.parse_conditional()
    }

    /// Parses a conditional expression.
    fn parse_conditional(&mut self) -> AngularExpression<'a> {
        let start = self.peek().map(|t| t.index).unwrap_or(0);
        let condition = self.parse_logical_or();

        if self.optional_character('?') {
            // The branches nest in the conditional, and a branch can be one itself.
            let true_exp = self.nested(Self::parse_pipe);
            let false_exp = if self.optional_character(':') {
                self.nested(Self::parse_pipe)
            } else {
                // Missing colon - emit error with the expression so far
                let end = self.input_index();
                let expression = self.source_substring(start, end);
                self.error(&format!(
                    "Conditional expression {expression} requires all 3 expressions"
                ));
                let empty_span = ParseSpan::new(end, end);
                let empty_source_span = empty_span.to_absolute(self.absolute_offset);
                AngularExpression::Empty(Box::new_in(
                    EmptyExpr { span: empty_span, source_span: empty_source_span },
                    &self.allocator,
                ))
            };

            let end = self.current_end_index();
            let span = ParseSpan::new(start, end);
            let source_span = span.to_absolute(self.absolute_offset);
            let cond = Conditional { span, source_span, condition, true_exp, false_exp };
            return AngularExpression::Conditional(Box::new_in(cond, &self.allocator));
        }

        condition
    }

    /// Parses nullish coalescing (??) expression.
    fn parse_nullish_coalescing(&mut self) -> AngularExpression<'a> {
        let start = self.peek().map(|t| t.index).unwrap_or(0);
        let mut left = self.parse_equality();

        while self.optional_operator("??") {
            let right = self.parse_equality();
            let end = self.current_end_index();
            let span = ParseSpan::new(start, end);
            let source_span = span.to_absolute(self.absolute_offset);
            let binary = Binary {
                span,
                source_span,
                operation: BinaryOperator::NullishCoalescing,
                left,
                right,
            };
            left = AngularExpression::Binary(Box::new_in(binary, &self.allocator));
        }

        left
    }

    /// Parses logical OR (||) expression.
    fn parse_logical_or(&mut self) -> AngularExpression<'a> {
        let start = self.peek().map(|t| t.index).unwrap_or(0);
        let mut left = self.parse_logical_and();

        while self.optional_operator("||") {
            let right = self.parse_logical_and();
            let end = self.current_end_index();
            let span = ParseSpan::new(start, end);
            let source_span = span.to_absolute(self.absolute_offset);
            let binary = Binary { span, source_span, operation: BinaryOperator::Or, left, right };
            left = AngularExpression::Binary(Box::new_in(binary, &self.allocator));
        }

        left
    }

    /// Parses logical AND (&&) expression.
    fn parse_logical_and(&mut self) -> AngularExpression<'a> {
        let start = self.peek().map(|t| t.index).unwrap_or(0);
        let mut left = self.parse_nullish_coalescing();

        while self.optional_operator("&&") {
            let right = self.parse_nullish_coalescing();
            let end = self.current_end_index();
            let span = ParseSpan::new(start, end);
            let source_span = span.to_absolute(self.absolute_offset);
            let binary = Binary { span, source_span, operation: BinaryOperator::And, left, right };
            left = AngularExpression::Binary(Box::new_in(binary, &self.allocator));
        }

        left
    }

    /// Parses equality expressions.
    fn parse_equality(&mut self) -> AngularExpression<'a> {
        let start = self.peek().map(|t| t.index).unwrap_or(0);
        let mut left = self.parse_relational();

        loop {
            let op = if self.optional_operator("===") {
                Some(BinaryOperator::StrictEqual)
            } else if self.optional_operator("!==") {
                Some(BinaryOperator::StrictNotEqual)
            } else if self.optional_operator("==") {
                Some(BinaryOperator::Equal)
            } else if self.optional_operator("!=") {
                Some(BinaryOperator::NotEqual)
            } else {
                None
            };

            if let Some(operation) = op {
                let right = self.parse_relational();
                let end = self.current_end_index();
                let span = ParseSpan::new(start, end);
                let source_span = span.to_absolute(self.absolute_offset);
                let binary = Binary { span, source_span, operation, left, right };
                left = AngularExpression::Binary(Box::new_in(binary, &self.allocator));
            } else {
                break;
            }
        }

        left
    }

    /// Parses relational expressions.
    fn parse_relational(&mut self) -> AngularExpression<'a> {
        let start = self.peek().map(|t| t.index).unwrap_or(0);
        let mut left = self.parse_additive();

        loop {
            let op = if self.optional_operator("<=") {
                Some(BinaryOperator::LessThanOrEqual)
            } else if self.optional_operator(">=") {
                Some(BinaryOperator::GreaterThanOrEqual)
            } else if self.optional_operator("<") {
                Some(BinaryOperator::LessThan)
            } else if self.optional_operator(">") {
                Some(BinaryOperator::GreaterThan)
            } else if self.optional_keyword("in") {
                Some(BinaryOperator::In)
            } else if self.optional_keyword("instanceof") {
                Some(BinaryOperator::Instanceof)
            } else {
                None
            };

            if let Some(operation) = op {
                let right = self.parse_additive();
                let end = self.current_end_index();
                let span = ParseSpan::new(start, end);
                let source_span = span.to_absolute(self.absolute_offset);
                let binary = Binary { span, source_span, operation, left, right };
                left = AngularExpression::Binary(Box::new_in(binary, &self.allocator));
            } else {
                break;
            }
        }

        left
    }

    /// Parses additive expressions.
    fn parse_additive(&mut self) -> AngularExpression<'a> {
        let start = self.peek().map(|t| t.index).unwrap_or(0);
        let mut left = self.parse_multiplicative();

        loop {
            let op = if self.optional_operator("+") {
                Some(BinaryOperator::Add)
            } else if self.optional_operator("-") {
                Some(BinaryOperator::Subtract)
            } else {
                None
            };

            if let Some(operation) = op {
                // A missing right operand is reported by `parse_primary`.
                let right = self.parse_multiplicative();
                let end = self.current_end_index();
                let span = ParseSpan::new(start, end);
                let source_span = span.to_absolute(self.absolute_offset);
                let binary = Binary { span, source_span, operation, left, right };
                left = AngularExpression::Binary(Box::new_in(binary, &self.allocator));
            } else {
                break;
            }
        }

        left
    }

    /// Parses multiplicative expressions.
    fn parse_multiplicative(&mut self) -> AngularExpression<'a> {
        let start = self.peek().map(|t| t.index).unwrap_or(0);
        let mut left = self.parse_exponentiation();

        loop {
            let op = if self.optional_operator("*") {
                Some(BinaryOperator::Multiply)
            } else if self.optional_operator("/") {
                Some(BinaryOperator::Divide)
            } else if self.optional_operator("%") {
                Some(BinaryOperator::Modulo)
            } else {
                None
            };

            if let Some(operation) = op {
                let right = self.parse_exponentiation();
                let end = self.current_end_index();
                let span = ParseSpan::new(start, end);
                let source_span = span.to_absolute(self.absolute_offset);
                let binary = Binary { span, source_span, operation, left, right };
                left = AngularExpression::Binary(Box::new_in(binary, &self.allocator));
            } else {
                break;
            }
        }

        left
    }

    /// Parses exponentiation expressions (`**`).
    ///
    /// Exponentiation is right-associative: `2 ** 3 ** 2` = `2 ** (3 ** 2)` = 512.
    /// JavaScript requires unary operators before exponentiation to be parenthesized.
    fn parse_exponentiation(&mut self) -> AngularExpression<'a> {
        let start = self.peek().map(|t| t.index).unwrap_or(0);
        let mut result = self.parse_prefix();

        while self.optional_operator("**") {
            // Check if the base is a unary expression that needs parentheses
            // This aligns with JavaScript semantics which require any unary operator
            // preceding the exponentiation operation to be explicitly grouped.
            // `++`/`--` are update expressions, which JS allows on the left of `**`.
            let is_unary = match &result {
                AngularExpression::Unary(u) => !u.operator.is_update(),
                AngularExpression::PrefixNot(_)
                | AngularExpression::TypeofExpression(_)
                | AngularExpression::VoidExpression(_) => true,
                _ => false,
            };
            if is_unary {
                // Angular reports it at the `**`, before consuming it.
                self.error_at_token(
                    "Unary operator used immediately before exponentiation expression. \
                     Parenthesis must be used to disambiguate operator precedence",
                    self.index - 1,
                );
                // Angular advances past the `**` after `error` skipped, so one token
                // more is passed over (`(-a ** 2) + 1` loses the `)`).
                self.advance();
            }

            // Right-associative: recursively parse the right side
            let right = self.nested(Self::parse_exponentiation);
            let end = self.current_end_index();
            let span = ParseSpan::new(start, end);
            let source_span = span.to_absolute(self.absolute_offset);
            let binary =
                Binary { span, source_span, operation: BinaryOperator::Power, left: result, right };
            result = AngularExpression::Binary(Box::new_in(binary, &self.allocator));
        }

        result
    }

    /// Parses prefix expressions. Every operand is parsed through here.
    fn parse_prefix(&mut self) -> AngularExpression<'a> {
        self.nested(Self::parse_prefix_operand)
    }

    /// Parses with `parse` an expression one level deeper in the tree. Every cycle of
    /// the parser's recursion goes through here (an operand, a conditional's branch,
    /// the right side of `**`), so this bounds the recursion: past `max_depth`, the
    /// rest of the input is skipped. Each level entered is a node of the tree, so an
    /// expression within `max_depth` is never cut.
    fn nested(&mut self, parse: fn(&mut Self) -> AngularExpression<'a>) -> AngularExpression<'a> {
        if self.nesting >= self.max_depth {
            depth_limit_reached();
            self.too_deep = true;
            self.index = self.tokens.len();
            let end = self.current_end_index();
            let span = ParseSpan::new(end, end);
            let source_span = span.to_absolute(self.absolute_offset);
            return AngularExpression::Empty(Box::new_in(
                EmptyExpr { span, source_span },
                &self.allocator,
            ));
        }
        self.nesting += 1;
        let expr = parse(self);
        self.nesting -= 1;
        expr
    }

    fn parse_prefix_operand(&mut self) -> AngularExpression<'a> {
        let start = self.peek().map(|t| t.index).unwrap_or(0);

        if let Some(operator) = self.peek_update_operator() {
            self.advance();
            let expr = self.parse_prefix();
            return self.make_update_expression(start, operator, expr, true);
        }

        if self.optional_operator("+") {
            let expr = self.parse_prefix();
            let end = self.current_end_index();
            let span = ParseSpan::new(start, end);
            let source_span = span.to_absolute(self.absolute_offset);
            let unary =
                Unary { span, source_span, operator: UnaryOperator::Plus, expr, is_prefix: true };
            return AngularExpression::Unary(Box::new_in(unary, &self.allocator));
        }

        if self.optional_operator("-") {
            let expr = self.parse_prefix();
            let end = self.current_end_index();
            let span = ParseSpan::new(start, end);
            let source_span = span.to_absolute(self.absolute_offset);
            let unary =
                Unary { span, source_span, operator: UnaryOperator::Minus, expr, is_prefix: true };
            return AngularExpression::Unary(Box::new_in(unary, &self.allocator));
        }

        if self.optional_operator("!") {
            let expression = self.parse_prefix();
            let end = self.current_end_index();
            let span = ParseSpan::new(start, end);
            let source_span = span.to_absolute(self.absolute_offset);
            let prefix_not = PrefixNot { span, source_span, expression };
            return AngularExpression::PrefixNot(Box::new_in(prefix_not, &self.allocator));
        }

        // Handle typeof keyword
        if self.optional_keyword("typeof") {
            let expression = self.parse_prefix();
            let end = self.current_end_index();
            let span = ParseSpan::new(start, end);
            let source_span = span.to_absolute(self.absolute_offset);
            let typeof_expr = TypeofExpression { span, source_span, expression };
            return AngularExpression::TypeofExpression(Box::new_in(typeof_expr, &self.allocator));
        }

        // Handle void keyword
        if self.optional_keyword("void") {
            let expression = self.parse_prefix();
            let end = self.current_end_index();
            let span = ParseSpan::new(start, end);
            let source_span = span.to_absolute(self.absolute_offset);
            let void_expr = VoidExpression { span, source_span, expression };
            return AngularExpression::VoidExpression(Box::new_in(void_expr, &self.allocator));
        }

        self.parse_call_chain()
    }

    /// Parses call chains (property access, method calls, etc.).
    fn parse_call_chain(&mut self) -> AngularExpression<'a> {
        // Capture start BEFORE parse_primary() to match Angular's behavior
        // This ensures the span covers the entire chain from the first token
        let start = self.peek().map(|t| t.index).unwrap_or(0);
        let mut result = self.parse_primary();

        loop {
            if self.optional_character('.') {
                result = self.parse_access_member(result, start, false);
            } else if self.optional_operator("?.") {
                // After `?.`, check for `(` (safe call), `[` (safe keyed read), or property
                if self.optional_character('(') {
                    result = self.parse_call(result, start, true);
                } else if self.optional_character('[') {
                    result = self.parse_keyed_read_or_write(result, start, true);
                } else {
                    result = self.parse_access_member(result, start, true);
                }
            } else if self.optional_character('[') {
                result = self.parse_keyed_read_or_write(result, start, false);
            } else if self.optional_character('(') {
                result = self.parse_call(result, start, false);
            } else if self.optional_operator("!") {
                // Postfix non-null assertion: expr!
                let end = self.current_end_index();
                let span = ParseSpan::new(start, end);
                let source_span = span.to_absolute(self.absolute_offset);
                let assert = NonNullAssert { span, source_span, expression: result };
                result = AngularExpression::NonNullAssert(Box::new_in(assert, &self.allocator));
            } else if let Some(token) = self.peek() {
                // Handle tagged template literals: tag`template`
                // Only NoSubstitutionTemplate and TemplateHead can start a tagged template
                // TemplateMiddle and TemplateTail are continuation tokens within template literals
                if token.is_no_substitution_template() || token.is_template_head() {
                    result = self.parse_tagged_template_literal(result, start);
                } else {
                    break;
                }
            } else {
                break;
            }
        }

        if let Some(operator) = self.peek_update_operator() {
            self.advance();
            return self.make_update_expression(start, operator, result, false);
        }

        // Check for assignment operator on PropertyRead (simple variable assignment like `a = b`)
        // Note: PropertyRead with property access (a.b = c) is handled in parse_access_member
        // and KeyedRead (a[b] = c) is handled in parse_keyed_read
        // Only check if result is a valid lvalue (PropertyRead or KeyedRead) - not literals, binaries, etc.
        let is_valid_lvalue =
            matches!(&result, AngularExpression::PropertyRead(_) | AngularExpression::KeyedRead(_));

        if is_valid_lvalue {
            if let Some(token) = self.peek() {
                if self.is_assignment_operator(token) {
                    // Clone the operation first to avoid borrow issues
                    let operation = token.str_value.clone();

                    if !self.action_mode {
                        if matches!(result, AngularExpression::PropertyRead(_)) {
                            // Angular's `parseAccessMember`: the `=` is consumed, the
                            // error reported (skipping the value) and the write dropped.
                            self.advance();
                            self.error("Bindings cannot contain assignments");
                            let span = self.make_span(start, self.current_end_index());
                            let source_span = span.to_absolute(self.absolute_offset);
                            return AngularExpression::Empty(Box::new_in(
                                EmptyExpr { span, source_span },
                                &self.allocator,
                            ));
                        }
                        // A keyed write, which Angular does not report in a binding:
                        // ours does, at the `=`, and parses the value.
                        self.push_error_at_token("Bindings cannot contain assignments", self.index);
                    }

                    self.advance();

                    // A missing rvalue is reported once, by `parse_primary`, as in Angular.

                    // Parse the value expression
                    let right = self.parse_conditional();

                    // Create Binary expression for assignment
                    let end = self.current_end_index();
                    let assign_span = ParseSpan::new(start, end);
                    let assign_source_span = assign_span.to_absolute(self.absolute_offset);
                    let binary_op = self.string_to_binary_operator(&operation);
                    let binary = Binary {
                        span: assign_span,
                        source_span: assign_source_span,
                        operation: binary_op,
                        left: result,
                        right,
                    };
                    return AngularExpression::Binary(Box::new_in(binary, &self.allocator));
                }
            }
        }

        result
    }

    /// The `++`/`--` operator at the current token, if any.
    fn peek_update_operator(&self) -> Option<UnaryOperator> {
        match self.peek() {
            Some(t) if t.is_operator("++") => Some(UnaryOperator::Increment),
            Some(t) if t.is_operator("--") => Some(UnaryOperator::Decrement),
            _ => None,
        }
    }

    /// Builds a `++`/`--` expression whose operator has already been consumed,
    /// or an empty expression when `operand` is not a valid target.
    fn make_update_expression(
        &mut self,
        start: u32,
        operator: UnaryOperator,
        expr: AngularExpression<'a>,
        is_prefix: bool,
    ) -> AngularExpression<'a> {
        let valid = self.validate_increment_decrement_target(&expr);
        let end = self.current_end_index();
        let span = self.make_span(start, end);
        let source_span = span.to_absolute(self.absolute_offset);
        if !valid {
            return AngularExpression::Empty(Box::new_in(
                EmptyExpr { span, source_span },
                &self.allocator,
            ));
        }
        let unary = Unary { span, source_span, operator, expr, is_prefix };
        AngularExpression::Unary(Box::new_in(unary, &self.allocator))
    }

    /// Checks that `++`/`--` is used in an action and targets a property or keyed read.
    ///
    /// Ported from Angular's `validateIncrementDecrementTarget`.
    fn validate_increment_decrement_target(&mut self, operand: &AngularExpression<'a>) -> bool {
        if !self.action_mode {
            self.error("Bindings cannot contain assignments");
            return false;
        }

        match operand.unwrap_write_target() {
            AngularExpression::PropertyRead(_) | AngularExpression::KeyedRead(_) => true,
            // The operand already reported its own error.
            AngularExpression::Empty(_) => false,
            AngularExpression::SafePropertyRead(_) | AngularExpression::SafeKeyedRead(_) => {
                self.error("The '?.' operator cannot be used in the assignment");
                false
            }
            _ => {
                self.error("The expression cannot be used in the assignment");
                false
            }
        }
    }

    /// Parses member access, as Angular's `parseAccessMember`.
    /// Note: The `.` or `?.` was already consumed before calling this.
    fn parse_access_member(
        &mut self,
        receiver: AngularExpression<'a>,
        start: u32,
        safe: bool,
    ) -> AngularExpression<'a> {
        // Angular reports a missing name "at" `readReceiver.span.end`, a character
        // offset that it uses as a token index. The receiver ends where the token
        // before the `.` ends, plus the interpolation offset, in UTF-16 units. Only the
        // byte offset is read here: counting UTF-16 units for every access would make
        // a long `a.b + a.b + ...` quadratic.
        let receiver_end_byte =
            self.index.checked_sub(2).and_then(|i| self.tokens.get(i)).map(|t| t.end as usize);

        // Set WRITABLE context so skip() will stop at assignment operators
        self.context |= ParseContextFlags::WRITABLE;
        let name_token = self.expect_identifier_or_keyword();
        if name_token.is_none() {
            let receiver_end = receiver_end_byte.map_or(0, |end| self.utf16_index(end))
                + self.interpolation_offset;
            self.error_at_token("Expected identifier for property access", receiver_end);
        }
        self.context ^= ParseContextFlags::WRITABLE;

        let (name, name_span) = if let Some(token) = name_token {
            // Check for method call
            if self.optional_character('(') {
                return self.parse_call_after_access(
                    receiver,
                    start,
                    token.str_value,
                    token.index,
                    token.end,
                    safe,
                );
            }
            let name_span = AbsoluteSourceSpan::new(
                self.absolute_offset + token.index,
                self.absolute_offset + token.end,
            );
            (token.str_value, Some(name_span))
        } else {
            (Ident::from_in("", self.allocator), None)
        };

        let end = self.current_end_index();
        let span = ParseSpan::new(start, end);
        let source_span = span.to_absolute(self.absolute_offset);
        // A missing name spans the whole access.
        let name_span = name_span.unwrap_or(source_span);

        let assignment =
            self.peek().filter(|t| self.is_assignment_operator(t)).map(|t| t.str_value);

        if safe {
            // Check for assignment on safe property access (not allowed)
            if assignment.is_some() {
                self.advance();
                self.error("The '?.' operator cannot be used in the assignment");
                return AngularExpression::Empty(Box::new_in(
                    EmptyExpr { span, source_span },
                    &self.allocator,
                ));
            }
            let read = SafePropertyRead { span, source_span, name_span, receiver, name };
            return AngularExpression::SafePropertyRead(Box::new_in(read, &self.allocator));
        }

        if let Some(operation) = assignment {
            if !self.action_mode {
                // The `=` is consumed, the error reported (skipping the value) and the
                // write dropped.
                self.advance();
                self.error("Bindings cannot contain assignments");
                let span = self.make_span(start, self.current_end_index());
                let source_span = span.to_absolute(self.absolute_offset);
                return AngularExpression::Empty(Box::new_in(
                    EmptyExpr { span, source_span },
                    &self.allocator,
                ));
            }

            // Create PropertyRead as the assignment target
            let property_read = PropertyRead { span, source_span, name_span, receiver, name };
            let left = AngularExpression::PropertyRead(Box::new_in(property_read, &self.allocator));

            // Consume the assignment operator
            self.advance();

            // A missing rvalue is reported once, by `parse_primary`, as in Angular.
            let right = self.parse_conditional();

            // Create Binary expression for assignment
            let end = self.current_end_index();
            let assign_span = ParseSpan::new(start, end);
            let assign_source_span = assign_span.to_absolute(self.absolute_offset);
            let binary_op = self.string_to_binary_operator(&operation);
            let binary = Binary {
                span: assign_span,
                source_span: assign_source_span,
                operation: binary_op,
                left,
                right,
            };
            return AngularExpression::Binary(Box::new_in(binary, &self.allocator));
        }

        let read = PropertyRead { span, source_span, name_span, receiver, name };
        AngularExpression::PropertyRead(Box::new_in(read, &self.allocator))
    }

    /// Parses a keyed read or write (`a[b]`, `a?.[b]`, `a[b] = c`), whose `[` was already
    /// consumed, with an explicit start position for the span. As in Angular's
    /// `parseKeyedReadOrWrite`, a write is also allowed in a binding, and all of it is in
    /// the writable context.
    fn parse_keyed_read_or_write(
        &mut self,
        receiver: AngularExpression<'a>,
        start: u32,
        safe: bool,
    ) -> AngularExpression<'a> {
        // In the writable context, an `=` is a recovery point for an unterminated key.
        self.context |= ParseContextFlags::WRITABLE;
        let result = self.parse_keyed_access(receiver, start, safe);
        self.context ^= ParseContextFlags::WRITABLE;
        result
    }

    /// The part of `parse_keyed_read_or_write` in the writable context.
    fn parse_keyed_access(
        &mut self,
        receiver: AngularExpression<'a>,
        start: u32,
        safe: bool,
    ) -> AngularExpression<'a> {
        self.rbrackets_expected += 1;

        // Parse the key expression - pipes are allowed inside keyed access
        let key = self.parse_pipe();

        // Angular checks the key after parsing it (`a[]` also reports the `]`).
        if matches!(key, AngularExpression::Empty(_)) {
            self.error("Key access cannot be empty");
        }

        // Decrement rbrackets_expected BEFORE expect_character so ] isn't a recovery point
        // during skip() - this allows = to be the recovery point for unterminated keys
        self.rbrackets_expected -= 1;
        self.expect_character(']');

        let end = self.current_end_index();
        let span = ParseSpan::new(start, end);
        let source_span = span.to_absolute(self.absolute_offset);

        // Check for assignment operator after keyed access
        if let Some(next_token) = self.peek() {
            if self.is_assignment_operator(next_token) {
                let operation = next_token.str_value.clone();
                self.advance();

                if safe {
                    self.error("The '?.' operator cannot be used in the assignment");
                    return AngularExpression::Empty(Box::new_in(
                        EmptyExpr { span, source_span },
                        &self.allocator,
                    ));
                }

                // Create KeyedRead as the assignment target
                let keyed_read = KeyedRead { span, source_span, receiver, key };
                let left = AngularExpression::KeyedRead(Box::new_in(keyed_read, &self.allocator));

                // A missing rvalue is reported once, by `parse_primary`, as in Angular.
                let right = self.parse_conditional();

                // Create Binary expression for assignment
                let end = self.current_end_index();
                let assign_span = ParseSpan::new(start, end);
                let assign_source_span = assign_span.to_absolute(self.absolute_offset);
                let binary_op = self.string_to_binary_operator(&operation);
                let binary = Binary {
                    span: assign_span,
                    source_span: assign_source_span,
                    operation: binary_op,
                    left,
                    right,
                };
                return AngularExpression::Binary(Box::new_in(binary, &self.allocator));
            }
        }

        if safe {
            let read = SafeKeyedRead { span, source_span, receiver, key };
            AngularExpression::SafeKeyedRead(Box::new_in(read, &self.allocator))
        } else {
            let read = KeyedRead { span, source_span, receiver, key };
            AngularExpression::KeyedRead(Box::new_in(read, &self.allocator))
        }
    }

    /// Parses a function call with an explicit start position for span calculation.
    fn parse_call(
        &mut self,
        receiver: AngularExpression<'a>,
        start: u32,
        safe: bool,
    ) -> AngularExpression<'a> {
        let arg_start = self.peek().map(|t| t.index).unwrap_or(0);
        let (args, arg_end) = self.parse_call_arguments();
        let end = self.current_end_index();

        let span = ParseSpan::new(start, end);
        let source_span = span.to_absolute(self.absolute_offset);
        let argument_span = AbsoluteSourceSpan::new(
            self.absolute_offset + arg_start,
            self.absolute_offset + arg_end,
        );

        if safe {
            let call = SafeCall { span, source_span, receiver, args, argument_span };
            AngularExpression::SafeCall(Box::new_in(call, &self.allocator))
        } else {
            let call = Call { span, source_span, receiver, args, argument_span };
            AngularExpression::Call(Box::new_in(call, &self.allocator))
        }
    }

    /// Parses call after member access.
    fn parse_call_after_access(
        &mut self,
        receiver: AngularExpression<'a>,
        start: u32,
        name: Ident<'a>,
        name_start: u32,
        name_end: u32,
        safe: bool,
    ) -> AngularExpression<'a> {
        // Create the property read for the method receiver (e.g., "foo.bar" in "foo.bar()")
        // The span covers from start to name_end (before the "(")
        let span = ParseSpan::new(start, name_end);
        let source_span = span.to_absolute(self.absolute_offset);
        let name_span = AbsoluteSourceSpan::new(
            self.absolute_offset + name_start,
            self.absolute_offset + name_end,
        );

        let method = if safe {
            let read = SafePropertyRead { span, source_span, name_span, receiver, name };
            AngularExpression::SafePropertyRead(Box::new_in(read, &self.allocator))
        } else {
            let read = PropertyRead { span, source_span, name_span, receiver, name };
            AngularExpression::PropertyRead(Box::new_in(read, &self.allocator))
        };

        // Then parse the call, using the receiver's start for the call's span
        self.parse_call(method, start, false)
    }

    /// Parses call arguments and returns the end position (before the closing paren).
    /// Note: The opening `(` was already consumed before calling this.
    fn parse_call_arguments(&mut self) -> (Vec<'a, AngularExpression<'a>>, u32) {
        self.rparens_expected += 1;
        let mut args = Vec::new_in(&self.allocator);

        // At the end of the input, an argument is parsed (and reported) as in Angular.
        if !self.peek().is_some_and(|t| t.is_character(')')) {
            loop {
                // Parse spread elements or regular arguments
                if self.peek().map(|t| t.is_operator("...")).unwrap_or(false) {
                    args.push(self.parse_spread_element());
                } else {
                    // Parse pipes inside function call arguments (e.g., `a(b | c)`)
                    args.push(self.parse_pipe());
                }
                if !self.optional_character(',') {
                    break;
                }
            }
        }

        // Capture the position before consuming ")"
        let arg_end = self.peek().map(|t| t.index).unwrap_or(self.source.len() as u32);

        self.expect_character(')');
        self.rparens_expected -= 1;
        (args, arg_end)
    }

    /// Checks if the current position is the start of an arrow function.
    ///
    /// This performs lookahead without advancing the parser position.
    /// Arrow functions can be:
    /// - `identifier => expr` (single parameter without parens)
    /// - `() => expr` (no parameters)
    /// - `(a, b, c) => expr` (parenthesized parameters)
    fn is_arrow_function(&self) -> bool {
        let start = self.index;
        let tokens = &self.tokens;

        // Need at least 2 tokens from start position for any arrow function
        if start + 2 > tokens.len() {
            return false;
        }

        // One parameter and no parens: `a => ...`
        if tokens[start].is_identifier() && tokens[start + 1].is_operator("=>") {
            return true;
        }

        // Multiple parenthesized params: `(a, b, ...) => ...`
        if tokens[start].is_character('(') {
            let mut i = start + 1;

            // Scan through identifiers and commas
            while i < tokens.len() {
                if !tokens[i].is_identifier() && !tokens[i].is_character(',') {
                    break;
                }
                i += 1;
            }

            // Check if we have `) => ...` - need at least 2 more tokens
            return i + 1 < tokens.len()
                && tokens[i].is_character(')')
                && tokens[i + 1].is_operator("=>");
        }

        false
    }

    /// Parses an arrow function expression.
    fn parse_arrow_function(&mut self, start: u32) -> AngularExpression<'a> {
        let params: Vec<'a, ArrowFunctionParameter<'a>>;

        if self.peek().is_some_and(|t| t.is_identifier()) {
            // Single parameter without parens: `a => ...`
            let token = self.peek().cloned();
            self.advance();
            if let Some(token) = token {
                let mut vec = Vec::new_in(&self.allocator);
                vec.push(self.get_arrow_function_identifier_arg(&token));
                params = vec;
            } else {
                params = Vec::new_in(&self.allocator);
            }
        } else if self.peek().is_some_and(|t| t.is_character('(')) {
            // Parenthesized parameters: `() => ...` or `(a, b) => ...`
            self.rparens_expected += 1;
            self.advance(); // consume '('
            params = self.parse_arrow_function_parameters();
            self.rparens_expected -= 1;
        } else {
            // Error case
            params = Vec::new_in(&self.allocator);
            let token_str = self.next_token_text();
            self.error(&format!("Unexpected token {token_str}"));
        }

        self.expect_operator("=>");
        let body: AngularExpression<'a>;

        if self.peek().is_some_and(|t| t.is_character('{')) {
            // Multi-line arrow function body with braces
            self.error("Multi-line arrow functions are not supported. If you meant to return an object literal, wrap it with parentheses.");
            let span = ParseSpan::new(start, self.current_end_index());
            let source_span = span.to_absolute(self.absolute_offset);
            body = AngularExpression::Empty(Box::new_in(
                EmptyExpr { span, source_span },
                &self.allocator,
            ));
        } else {
            // Arrow function can contain assignments even in a binding context
            let prev_action_mode = self.action_mode;
            self.action_mode = true;
            body = self.parse_expression();
            self.action_mode = prev_action_mode;
        }

        let end = self.current_end_index();
        let span = ParseSpan::new(start, end);
        let source_span = span.to_absolute(self.absolute_offset);
        let arrow_fn = ArrowFunction { span, source_span, parameters: params, body };
        AngularExpression::ArrowFunction(Box::new_in(arrow_fn, &self.allocator))
    }

    /// Parses arrow function parameters inside parentheses.
    /// Note: The opening `(` was already consumed.
    fn parse_arrow_function_parameters(&mut self) -> Vec<'a, ArrowFunctionParameter<'a>> {
        let mut params = Vec::new_in(&self.allocator);

        if !self.optional_character(')') {
            loop {
                if self.peek().is_some_and(|t| t.is_identifier()) {
                    let token = self.peek().cloned();
                    self.advance();
                    if let Some(token) = token {
                        params.push(self.get_arrow_function_identifier_arg(&token));
                    }

                    if self.optional_character(')') {
                        break;
                    }
                    self.expect_character(',');
                } else {
                    let token_str = self.next_token_text();
                    self.error(&format!("Unexpected token {token_str}"));
                    break;
                }
            }
        }

        params
    }

    /// Creates an arrow function parameter from an identifier token.
    fn get_arrow_function_identifier_arg(&self, token: &Token<'a>) -> ArrowFunctionParameter<'a> {
        let span = ParseSpan::new(token.index, token.end);
        let source_span = span.to_absolute(self.absolute_offset);
        ArrowFunctionParameter { name: token.str_value.clone(), span, source_span }
    }

    /// Parses a primary expression.
    fn parse_primary(&mut self) -> AngularExpression<'a> {
        let start = self.peek().map(|t| t.index).unwrap_or(0);

        // Check for arrow function first (before parenthesized expression)
        if self.is_arrow_function() {
            return self.parse_arrow_function(start);
        }

        // Parenthesized expression
        if self.optional_character('(') {
            self.rparens_expected += 1;
            // Parse pipes inside parenthesized expressions (e.g., `(a | b)`)
            let expression = self.parse_pipe();
            if !self.optional_character(')') {
                // Use "Missing closing parentheses" (not "expected )")
                // to match Angular's error message format
                self.error("Missing closing parentheses");
                // Try to consume the closing paren if error recovery found one
                self.optional_character(')');
            }
            self.rparens_expected -= 1;
            let end = self.current_end_index();
            let span = ParseSpan::new(start, end);
            let source_span = span.to_absolute(self.absolute_offset);
            let paren = ParenthesizedExpression { span, source_span, expression };
            return AngularExpression::ParenthesizedExpression(Box::new_in(paren, &self.allocator));
        }

        // Array literal
        if self.optional_character('[') {
            return self.parse_array_literal(start);
        }

        // Object literal
        if self.optional_character('{') {
            return self.parse_object_literal(start);
        }

        // Check for token
        if let Some(token) = self.peek().cloned() {
            // Number literal
            if token.is_number() {
                self.advance();
                let span = ParseSpan::new(token.index, token.end);
                let source_span = span.to_absolute(self.absolute_offset);
                let lit = LiteralPrimitive {
                    span,
                    source_span,
                    value: LiteralValue::Number(token.num_value),
                };
                return AngularExpression::LiteralPrimitive(Box::new_in(lit, &self.allocator));
            }

            // String literal
            if token.is_string() {
                self.advance();
                let span = ParseSpan::new(token.index, token.end);
                let source_span = span.to_absolute(self.absolute_offset);
                let lit = LiteralPrimitive {
                    span,
                    source_span,
                    value: LiteralValue::String(token.str_value.clone()),
                };
                return AngularExpression::LiteralPrimitive(Box::new_in(lit, &self.allocator));
            }

            // Template literal (no substitutions)
            if token.is_no_substitution_template() {
                self.advance();
                let span = ParseSpan::new(token.index, token.end);
                let source_span = span.to_absolute(self.absolute_offset);
                let mut elements = Vec::new_in(&self.allocator);
                elements.push(TemplateLiteralElement {
                    span,
                    source_span,
                    text: token.str_value.clone(),
                });
                let tpl = TemplateLiteral {
                    span,
                    source_span,
                    elements,
                    expressions: Vec::new_in(&self.allocator),
                };
                return AngularExpression::TemplateLiteral(Box::new_in(tpl, &self.allocator));
            }

            // Template literal (with substitutions)
            if token.is_template_head() {
                return self.parse_template_literal(start, token.clone());
            }

            // Regex literal (starts with RegExpBody token)
            if token.is_regexp_body() {
                return self.parse_regex_literal(token.clone());
            }

            // Keywords. Only these start an expression; any other (`in`, `as`, `let`,
            // ...) is reported by the fallback below, as in Angular.
            if token.is_keyword()
                && matches!(
                    token.str_value.as_str(),
                    "true" | "false" | "null" | "undefined" | "this"
                )
            {
                self.advance();
                let span = ParseSpan::new(token.index, token.end);
                let source_span = span.to_absolute(self.absolute_offset);

                match token.str_value.as_str() {
                    "true" => {
                        let lit = LiteralPrimitive {
                            span,
                            source_span,
                            value: LiteralValue::Boolean(true),
                        };
                        return AngularExpression::LiteralPrimitive(Box::new_in(
                            lit,
                            &self.allocator,
                        ));
                    }
                    "false" => {
                        let lit = LiteralPrimitive {
                            span,
                            source_span,
                            value: LiteralValue::Boolean(false),
                        };
                        return AngularExpression::LiteralPrimitive(Box::new_in(
                            lit,
                            &self.allocator,
                        ));
                    }
                    "null" => {
                        let lit = LiteralPrimitive { span, source_span, value: LiteralValue::Null };
                        return AngularExpression::LiteralPrimitive(Box::new_in(
                            lit,
                            &self.allocator,
                        ));
                    }
                    "undefined" => {
                        let lit =
                            LiteralPrimitive { span, source_span, value: LiteralValue::Undefined };
                        return AngularExpression::LiteralPrimitive(Box::new_in(
                            lit,
                            &self.allocator,
                        ));
                    }
                    _ => {
                        let receiver = ThisReceiver { span, source_span };
                        return AngularExpression::ThisReceiver(Box::new_in(
                            receiver,
                            &self.allocator,
                        ));
                    }
                }
            }

            // Private identifier - not supported in Angular expressions. The error
            // skips past it.
            if token.is_private_identifier() {
                let name = token.str_value.to_string();
                self.error(&format!(
                    "Private identifiers are not supported. Unexpected private identifier: {name}"
                ));
                let span = self.make_span(start, self.current_end_index());
                let source_span = span.to_absolute(self.absolute_offset);
                let empty = EmptyExpr { span, source_span };
                return AngularExpression::Empty(Box::new_in(empty, &self.allocator));
            }

            // Identifier
            if token.is_identifier() {
                // Get prev_end before consuming the token
                let prev_end = self.previous_end();
                self.advance();
                // Angular reads it as a member access, which ends the writable context
                // around it too: after the `b` in `a[b = ) = c]`, an `=` is no recovery point.
                self.context |= ParseContextFlags::WRITABLE;
                self.context ^= ParseContextFlags::WRITABLE;
                let (span, source_span) = self.make_absolute_spans(token.index, token.end);
                // ImplicitReceiver spans from previous token end to current token start
                // This covers any whitespace between tokens (Angular behavior)
                let (implicit_span, implicit_source_span) =
                    self.make_absolute_spans(prev_end, token.index);
                let implicit =
                    ImplicitReceiver { span: implicit_span, source_span: implicit_source_span };
                let receiver =
                    AngularExpression::ImplicitReceiver(Box::new_in(implicit, &self.allocator));
                let name_span = source_span;
                let read = PropertyRead {
                    span,
                    source_span,
                    name_span,
                    receiver,
                    name: token.str_value.clone(),
                };
                return AngularExpression::PropertyRead(Box::new_in(read, &self.allocator));
            }
        }

        // Nothing matched a primary expression. If the input ran out partway
        // through an expression (e.g. the right operand of `'foo' in`), Angular
        // reports "Unexpected end of expression: {input}"; a token that starts no
        // expression is reported as unexpected (and skipped). Truly empty input has
        // no tokens at all and must stay error-free (`checkAction('')`).
        if let Some(token) = self.peek() {
            let token = Self::token_text(token);
            self.error(&format!("Unexpected token {token}"));
        } else if !self.tokens.is_empty() {
            self.error(&format!("Unexpected end of expression: {}", self.error_input()));
        }

        // Empty expression - use make_span to handle the case where start > current_end_index
        // This matches Angular's workaround for empty expressions after commas, etc.
        let span = self.make_span(start, self.current_end_index());
        let source_span = span.to_absolute(self.absolute_offset);
        let empty = EmptyExpr { span, source_span };
        AngularExpression::Empty(Box::new_in(empty, &self.allocator))
    }

    /// Parses an array literal.
    /// Note: The opening `[` was already consumed before calling this.
    fn parse_array_literal(&mut self, start: u32) -> AngularExpression<'a> {
        self.rbrackets_expected += 1;
        let mut expressions = Vec::new_in(&self.allocator);

        loop {
            if self.peek().map(|t| t.is_operator("...")).unwrap_or(false) {
                expressions.push(self.parse_spread_element());
            } else if !self.peek().is_some_and(|t| t.is_character(']')) {
                // Pipes are allowed inside array literal elements
                expressions.push(self.parse_pipe());
            } else {
                break;
            }
            if !self.optional_character(',') {
                break;
            }
        }

        self.rbrackets_expected -= 1;
        self.expect_character(']');
        let end = self.current_end_index();
        let span = ParseSpan::new(start, end);
        let source_span = span.to_absolute(self.absolute_offset);
        let arr = LiteralArray { span, source_span, expressions };
        AngularExpression::LiteralArray(Box::new_in(arr, &self.allocator))
    }

    /// Parses a template literal with substitutions.
    fn parse_template_literal(&mut self, start: u32, head: Token<'a>) -> AngularExpression<'a> {
        let tpl = self.parse_template_literal_parts(start, head);
        AngularExpression::TemplateLiteral(Box::new_in(tpl, &self.allocator))
    }

    /// Parses the parts of a template literal that starts with `head` (a TemplateHead
    /// token), as Angular's `parseTemplateLiteral`: each `${...}` is parsed with `}` as a
    /// recovery point and then `}` is expected; tokens up to the next template part are
    /// skipped.
    fn parse_template_literal_parts(&mut self, start: u32, head: Token<'a>) -> TemplateLiteral<'a> {
        self.advance(); // Consume the TemplateHead token

        let mut elements = Vec::new_in(&self.allocator);
        let mut expressions = Vec::new_in(&self.allocator);

        // Add the first element from TemplateHead
        let head_span = ParseSpan::new(head.index, head.end);
        let head_source_span = head_span.to_absolute(self.absolute_offset);
        elements.push(TemplateLiteralElement {
            span: head_span,
            source_span: head_source_span,
            text: head.str_value.clone(),
        });

        // Parse expressions and template parts
        'parts: loop {
            // The lexer emits ${ as an operator token - skip it
            self.optional_operator("${");

            // `}` is a recovery point until it is expected
            self.rbraces_expected += 1;

            // Parse the expression inside ${...}
            // Use parse_pipe to allow pipes inside template interpolations
            let expr = self.parse_pipe();

            if matches!(expr, AngularExpression::Empty(_)) {
                self.error("Template literal interpolation cannot be empty");
            }

            expressions.push(expr);

            self.expect_character('}');
            self.rbraces_expected -= 1;

            // Skip ahead to the next template part, as Angular does after an error,
            // reporting the lexer errors on the way.
            while let Some(token) = self.peek().cloned() {
                if token.is_error() {
                    self.push_lexer_error(self.index, self.index);
                } else if token.is_template_middle() || token.is_template_tail() {
                    self.advance();
                    let part_span = ParseSpan::new(token.index, token.end);
                    let part_source_span = part_span.to_absolute(self.absolute_offset);
                    elements.push(TemplateLiteralElement {
                        span: part_span,
                        source_span: part_source_span,
                        text: token.str_value.clone(),
                    });
                    if token.is_template_middle() {
                        continue 'parts;
                    }
                    break 'parts;
                }
                self.advance();
            }
            break;
        }

        let end = self.current_end_index();
        let span = ParseSpan::new(start, end);
        let source_span = span.to_absolute(self.absolute_offset);
        TemplateLiteral { span, source_span, elements, expressions }
    }

    /// Parses a tagged template literal with an explicit start position for span calculation.
    fn parse_tagged_template_literal(
        &mut self,
        tag: AngularExpression<'a>,
        start: u32,
    ) -> AngularExpression<'a> {
        // Get the template token
        if let Some(token) = self.peek().cloned() {
            // Parse the template part
            let template_expr = if token.is_no_substitution_template() {
                // Simple template without interpolations
                self.advance();
                let span = ParseSpan::new(token.index, token.end);
                let source_span = span.to_absolute(self.absolute_offset);

                let mut elements = Vec::new_in(&self.allocator);
                elements.push(TemplateLiteralElement {
                    span,
                    source_span,
                    text: token.str_value.clone(),
                });

                let expressions = Vec::new_in(&self.allocator);
                TemplateLiteral { span, source_span, elements, expressions }
            } else if token.is_template_head() {
                // Template with interpolations, parsed as an untagged one
                self.parse_template_literal_parts(token.index, token)
            } else {
                // This shouldn't happen since we checked is_template() in the caller
                self.error("Expected template literal after tag");
                return tag;
            };

            let end = self.current_end_index();
            let span = ParseSpan::new(start, end);
            let source_span = span.to_absolute(self.absolute_offset);

            let tagged = TaggedTemplateLiteral { span, source_span, tag, template: template_expr };
            return AngularExpression::TaggedTemplateLiteral(Box::new_in(tagged, &self.allocator));
        }

        // No template token found, just return the tag
        tag
    }

    /// Parses a regex literal.
    /// The lexer emits separate RegExpBody and RegExpFlags tokens.
    fn parse_regex_literal(&mut self, token: Token<'a>) -> AngularExpression<'a> {
        let start = token.index;
        let body = token.str_value.clone();
        self.advance();

        // Check for optional flags token
        let (flags, end) = match self.peek().cloned() {
            Some(t) if t.is_regexp_flags() => {
                self.advance();
                self.check_regex_flags(&t);
                (Some(t.str_value), t.end)
            }
            _ => (None, token.end),
        };

        let span = ParseSpan::new(start, end);
        let source_span = span.to_absolute(self.absolute_offset);

        let regex = RegularExpressionLiteral { span, source_span, body, flags };
        AngularExpression::RegularExpressionLiteral(Box::new_in(regex, &self.allocator))
    }

    /// Angular's checks of a regular expression's flags (in `parseRegularExpressionLiteral`):
    /// each error is located, by a quirk, at the token whose index is the flag's column.
    fn check_regex_flags(&mut self, flags: &Token<'a>) {
        let start = self.token_utf16_index(flags);
        let mut seen = std::vec::Vec::new();
        for (i, flag) in flags.str_value.chars().enumerate() {
            if !matches!(flag, 'd' | 'g' | 'i' | 'm' | 's' | 'u' | 'v' | 'y') {
                self.error_at_token(
                    &format!(
                        "Unsupported regular expression flag \"{flag}\". The supported flags are: \"d\", \"g\", \"i\", \"m\", \"s\", \"u\", \"v\", \"y\""
                    ),
                    start + i,
                );
            } else if seen.contains(&flag) {
                self.error_at_token(
                    &format!("Duplicate regular expression flag \"{flag}\""),
                    start + i,
                );
            } else {
                seen.push(flag);
            }
        }
        // Not an error in Angular's parser, so it skips nothing; it is located at the flags
        // (the token before the current one).
        if seen.contains(&'u') && seen.contains(&'v') {
            self.push_error_at_token(
                "Regular expression flags 'u' and 'v' cannot be used together",
                self.index.saturating_sub(1),
            );
        }
    }

    /// Parses an object literal.
    /// Note: The opening `{` was already consumed before calling this.
    fn parse_object_literal(&mut self, start: u32) -> AngularExpression<'a> {
        let mut keys = Vec::new_in(&self.allocator);
        let mut values = Vec::new_in(&self.allocator);

        // Angular's `parseLiteralMap`: at the end of the input a property is still
        // parsed (and reported), and `}` stops being a recovery point before it is
        // expected.
        if !self.optional_character('}') {
            self.rbraces_expected += 1;
            loop {
                let (key, value) = self.parse_object_property();
                keys.push(key);
                values.push(value);
                if !self.optional_character(',') {
                    break;
                }
                // Handle trailing comma: if next token is '}', break (don't add empty entry)
                if self.peek().is_some_and(|t| t.is_character('}')) {
                    break;
                }
            }
            self.rbraces_expected -= 1;
            self.expect_character('}');
        }

        let end = self.current_end_index();
        let span = ParseSpan::new(start, end);
        let source_span = span.to_absolute(self.absolute_offset);
        let obj = LiteralMap { span, source_span, keys, values };
        AngularExpression::LiteralMap(Box::new_in(obj, &self.allocator))
    }

    /// Parses an object property.
    fn parse_object_property(&mut self) -> (LiteralMapKey<'a>, AngularExpression<'a>) {
        // Check for spread: `...expr`
        if self.peek().map(|t| t.is_operator("...")).unwrap_or(false) {
            let key_start = self.peek().map(|t| t.index).unwrap_or(0);
            self.advance(); // consume '...'
            let key_end = self.current_end_index();
            let span = ParseSpan::new(key_start, key_end);
            let source_span = span.to_absolute(self.absolute_offset);
            let key = LiteralMapKey::Spread(LiteralMapSpreadKey { span, source_span });
            let value = self.parse_pipe();
            return (key, value);
        }

        if let Some(token) = self.peek().cloned() {
            // String key
            if token.is_string() {
                self.advance();
                let key = LiteralMapKey::Property(LiteralMapPropertyKey {
                    key: token.str_value.clone(),
                    quoted: true,
                    is_shorthand_initialized: false,
                });
                self.expect_character(':');
                let value = self.parse_pipe();
                return (key, value);
            }

            // Identifier key
            if token.is_identifier() || token.is_keyword() {
                // Capture prev_end before advancing
                let prev_end = self.previous_end();
                self.advance();
                let key_name = token.str_value.clone();

                // Check for shorthand
                if !self.peek().map(|t| t.is_character(':')).unwrap_or(false) {
                    let key = LiteralMapKey::Property(LiteralMapPropertyKey {
                        key: key_name.clone(),
                        quoted: false,
                        is_shorthand_initialized: true,
                    });
                    // Create property read for shorthand
                    let span = ParseSpan::new(token.index, token.end);
                    let source_span = span.to_absolute(self.absolute_offset);
                    // ImplicitReceiver spans from previous token end to current token start
                    // This covers any whitespace between tokens (Angular behavior)
                    let implicit_span = ParseSpan::new(prev_end, token.index);
                    let implicit_source_span = implicit_span.to_absolute(self.absolute_offset);
                    let implicit =
                        ImplicitReceiver { span: implicit_span, source_span: implicit_source_span };
                    let receiver =
                        AngularExpression::ImplicitReceiver(Box::new_in(implicit, &self.allocator));
                    let name_span = source_span;
                    let read =
                        PropertyRead { span, source_span, name_span, receiver, name: key_name };
                    let value = AngularExpression::PropertyRead(Box::new_in(read, &self.allocator));
                    return (key, value);
                }

                let key = LiteralMapKey::Property(LiteralMapPropertyKey {
                    key: key_name,
                    quoted: false,
                    is_shorthand_initialized: false,
                });
                self.expect_character(':');
                let value = self.parse_pipe();
                return (key, value);
            }
        }

        // No key: Angular's `expectIdentifierOrKeywordOrString` reports the token (a
        // private identifier too) and skips ahead; the key is `''` and a value
        // follows only after a `:`.
        let key_start = self.input_index();
        self.expect_identifier_or_keyword_or_string();
        let key = LiteralMapKey::Property(LiteralMapPropertyKey {
            key: Ident::from_in("", &self.allocator),
            quoted: false,
            is_shorthand_initialized: false,
        });
        if self.optional_character(':') {
            return (key, self.parse_pipe());
        }
        let span = self.make_span(key_start, self.current_end_index());
        let source_span = span.to_absolute(self.absolute_offset);
        let empty = EmptyExpr { span, source_span };
        (key, AngularExpression::Empty(Box::new_in(empty, &self.allocator)))
    }

    /// Parses a spread element: `...expr`.
    fn parse_spread_element(&mut self) -> AngularExpression<'a> {
        let spread_start = self.peek().map(|t| t.index).unwrap_or(0);

        if !self.optional_operator("...") {
            self.error("Spread element must start with '...' operator");
        }

        let expression = self.parse_pipe();
        let end = self.current_end_index();
        let span = ParseSpan::new(spread_start, end);
        let source_span = span.to_absolute(self.absolute_offset);
        let spread = SpreadElement { span, source_span, expression };
        AngularExpression::SpreadElement(Box::new_in(spread, &self.allocator))
    }

    /// Parses the name after a pipe `|`. A missing name reports an error and gives
    /// `''`, with `full_span_end` set to where the pipe's span ends.
    /// Returns `(name, name_start, name_end, full_span_end)`.
    fn parse_pipe_name(&mut self) -> (Ident<'a>, u32, u32, Option<u32>) {
        let name_start = self.next_index_or_len();
        if let Some(token) = self.expect_identifier_or_keyword() {
            return (token.str_value, name_start, token.end, None);
        }
        // No valid identifier was found (the error skipped ahead), so we'll assume an
        // empty pipe name (''). The fullSpanEnd tracks whitespace after the pipe.
        let full_span_end = self.next_index_or_len();
        (Ident::from_in("", self.allocator), name_start, full_span_end, Some(full_span_end))
    }

    /// Parses a pipe expression.
    fn parse_pipe(&mut self) -> AngularExpression<'a> {
        let start = self.peek().map(|t| t.index).unwrap_or(0);
        // A missing operand or argument (`| a`, `a | b:`) is reported by `parse_primary`.
        let mut result = self.parse_expression();

        if !self.optional_operator("|") {
            return result;
        }

        // Pipes are not allowed in action expressions
        if self.action_mode {
            self.error("Cannot have a pipe in an action expression");
        }

        loop {
            let (name, name_start, name_end, full_span_end) = self.parse_pipe_name();

            // Parse pipe arguments
            let mut args = Vec::new_in(&self.allocator);
            while self.optional_character(':') {
                args.push(self.parse_expression());
            }

            // Calculate spans
            let end = full_span_end.unwrap_or_else(|| self.current_end_index());
            let span = ParseSpan::new(start, end);
            let source_span = span.to_absolute(self.absolute_offset);
            let name_span = AbsoluteSourceSpan::new(
                self.absolute_offset + name_start,
                self.absolute_offset + name_end,
            );

            let pipe = BindingPipe {
                span,
                source_span,
                name_span,
                exp: result,
                name,
                args,
                pipe_type: BindingPipeType::ReferencedByName,
            };
            result = AngularExpression::BindingPipe(Box::new_in(pipe, &self.allocator));

            // Continue if there's another pipe
            if !self.optional_operator("|") {
                break;
            }
        }

        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_identifier() {
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "foo");
        let result = parser.parse_simple_binding();
        assert!(matches!(result.ast, AngularExpression::PropertyRead(_)));
    }

    #[test]
    fn test_parse_number() {
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "42");
        let result = parser.parse_simple_binding();
        assert!(matches!(result.ast, AngularExpression::LiteralPrimitive(_)));
    }

    #[test]
    fn test_parse_binary() {
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "1 + 2");
        let result = parser.parse_simple_binding();
        assert!(matches!(result.ast, AngularExpression::Binary(_)));
    }

    #[test]
    fn test_parse_in_operator() {
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "key in object");
        let result = parser.parse_simple_binding();
        assert!(matches!(result.ast, AngularExpression::Binary(_)));
        if let AngularExpression::Binary(bin) = result.ast {
            assert_eq!(bin.operation, BinaryOperator::In);
        }
    }

    #[test]
    fn test_parse_property_read() {
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "foo.bar");
        let result = parser.parse_simple_binding();
        assert!(matches!(result.ast, AngularExpression::PropertyRead(_)));
    }

    #[test]
    fn test_parse_method_call() {
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "foo.bar()");
        let result = parser.parse_simple_binding();
        assert!(matches!(result.ast, AngularExpression::Call(_)));
    }

    #[test]
    fn test_parse_array() {
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "[1, 2, 3]");
        let result = parser.parse_simple_binding();
        assert!(matches!(result.ast, AngularExpression::LiteralArray(_)));
    }

    #[test]
    fn test_parse_object() {
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "{a: 1, b: 2}");
        let result = parser.parse_simple_binding();
        assert!(matches!(result.ast, AngularExpression::LiteralMap(_)));
    }

    #[test]
    fn test_parse_keyed_read() {
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "obj[key]");
        let result = parser.parse_simple_binding();
        assert!(matches!(result.ast, AngularExpression::KeyedRead(_)));
    }

    #[test]
    fn test_parse_safe_keyed_read() {
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "obj?.[key]");
        let result = parser.parse_simple_binding();
        assert!(matches!(result.ast, AngularExpression::SafeKeyedRead(_)));
    }

    #[test]
    fn test_parse_safe_call() {
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "fn?.()");
        let result = parser.parse_simple_binding();
        assert!(matches!(result.ast, AngularExpression::SafeCall(_)));
    }

    #[test]
    fn test_parse_safe_property_read() {
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "obj?.prop");
        let result = parser.parse_simple_binding();
        assert!(matches!(result.ast, AngularExpression::SafePropertyRead(_)));
    }

    #[test]
    fn test_parse_typeof() {
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "typeof value");
        let result = parser.parse_simple_binding();
        assert!(matches!(result.ast, AngularExpression::TypeofExpression(_)));
    }

    #[test]
    fn test_parse_void() {
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "void 0");
        let result = parser.parse_simple_binding();
        assert!(matches!(result.ast, AngularExpression::VoidExpression(_)));
    }

    #[test]
    fn test_parse_nested_typeof() {
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "typeof obj.prop");
        let result = parser.parse_simple_binding();
        assert!(matches!(result.ast, AngularExpression::TypeofExpression(_)));
    }

    #[test]
    fn test_parse_simple_template_literal() {
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "`hello world`");
        let result = parser.parse_simple_binding();
        assert!(matches!(result.ast, AngularExpression::TemplateLiteral(_)));
        if let AngularExpression::TemplateLiteral(tpl) = result.ast {
            assert_eq!(tpl.elements.len(), 1);
            assert_eq!(tpl.expressions.len(), 0);
            assert_eq!(tpl.elements[0].text.as_str(), "hello world");
        }
    }

    #[test]
    fn test_parse_template_literal_with_expression() {
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "`hello ${name}`");
        let result = parser.parse_simple_binding();
        assert!(matches!(result.ast, AngularExpression::TemplateLiteral(_)));
        if let AngularExpression::TemplateLiteral(tpl) = result.ast {
            assert_eq!(tpl.elements.len(), 2);
            assert_eq!(tpl.expressions.len(), 1);
            assert_eq!(tpl.elements[0].text.as_str(), "hello ");
            assert_eq!(tpl.elements[1].text.as_str(), "");
        }
    }

    #[test]
    fn test_parse_template_literal_with_multiple_expressions() {
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "`${a} + ${b} = ${c}`");
        let result = parser.parse_simple_binding();
        assert!(matches!(result.ast, AngularExpression::TemplateLiteral(_)));
        if let AngularExpression::TemplateLiteral(tpl) = result.ast {
            assert_eq!(tpl.elements.len(), 4);
            assert_eq!(tpl.expressions.len(), 3);
            assert_eq!(tpl.elements[0].text.as_str(), "");
            assert_eq!(tpl.elements[1].text.as_str(), " + ");
            assert_eq!(tpl.elements[2].text.as_str(), " = ");
            assert_eq!(tpl.elements[3].text.as_str(), "");
        }
    }

    // ========================================================================
    // Template binding (microsyntax) tests
    // ========================================================================

    #[test]
    fn test_parse_template_bindings_simple_ngif() {
        // *ngIf="condition"
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "condition");
        let key = TemplateBindingIdentifier {
            source: Ident::from("ngIf"),
            span: AbsoluteSourceSpan::new(0, 4),
        };
        let result = parser.parse_template_bindings(key);

        assert_eq!(result.bindings.len(), 1);
        assert!(result.errors.is_empty());

        // First binding: ngIf = condition
        match &result.bindings[0] {
            TemplateBinding::Expression(expr) => {
                assert_eq!(expr.key.source.as_str(), "ngIf");
                assert!(expr.value.is_some());
            }
            _ => panic!("Expected expression binding"),
        }
    }

    #[test]
    fn test_parse_template_bindings_ngfor_let() {
        // *ngFor="let item of items"
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "let item of items");
        let key = TemplateBindingIdentifier {
            source: Ident::from("ngFor"),
            span: AbsoluteSourceSpan::new(0, 5),
        };
        let result = parser.parse_template_bindings(key);

        assert!(result.errors.is_empty(), "Errors: {:?}", result.errors);
        assert_eq!(result.bindings.len(), 3);

        // First binding: ngFor (no value since starts with let)
        match &result.bindings[0] {
            TemplateBinding::Expression(expr) => {
                assert_eq!(expr.key.source.as_str(), "ngFor");
                assert!(expr.value.is_none());
            }
            _ => panic!("Expected expression binding"),
        }

        // Second binding: let item (variable binding with no value - Angular behavior)
        match &result.bindings[1] {
            TemplateBinding::Variable(var) => {
                assert_eq!(var.key.source.as_str(), "item");
                assert!(var.value.is_none());
            }
            _ => panic!("Expected variable binding"),
        }

        // Third binding: ngForOf = items
        match &result.bindings[2] {
            TemplateBinding::Expression(expr) => {
                assert_eq!(expr.key.source.as_str(), "ngForOf");
                assert!(expr.value.is_some());
            }
            _ => panic!("Expected expression binding"),
        }
    }

    #[test]
    fn test_parse_template_bindings_ngfor_with_index() {
        // *ngFor="let item of items; let i = index"
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "let item of items; let i = index");
        let key = TemplateBindingIdentifier {
            source: Ident::from("ngFor"),
            span: AbsoluteSourceSpan::new(0, 5),
        };
        let result = parser.parse_template_bindings(key);

        assert!(result.errors.is_empty(), "Errors: {:?}", result.errors);
        assert_eq!(result.bindings.len(), 4);

        // First: ngFor (no value)
        match &result.bindings[0] {
            TemplateBinding::Expression(expr) => {
                assert_eq!(expr.key.source.as_str(), "ngFor");
            }
            _ => panic!("Expected expression binding"),
        }

        // Second: let item (no value)
        match &result.bindings[1] {
            TemplateBinding::Variable(var) => {
                assert_eq!(var.key.source.as_str(), "item");
                assert!(var.value.is_none());
            }
            _ => panic!("Expected variable binding"),
        }

        // Third: ngForOf = items
        match &result.bindings[2] {
            TemplateBinding::Expression(expr) => {
                assert_eq!(expr.key.source.as_str(), "ngForOf");
            }
            _ => panic!("Expected expression binding"),
        }

        // Fourth: let i = index (value as-is, not prefixed with directive name)
        match &result.bindings[3] {
            TemplateBinding::Variable(var) => {
                assert_eq!(var.key.source.as_str(), "i");
                assert!(var.value.is_some());
                assert_eq!(var.value.as_ref().unwrap().source.as_str(), "index");
            }
            _ => panic!("Expected variable binding"),
        }
    }

    #[test]
    fn test_parse_template_bindings_ngfor_with_trackby() {
        // *ngFor="let item of items; trackBy: trackByFn"
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "let item of items; trackBy: trackByFn");
        let key = TemplateBindingIdentifier {
            source: Ident::from("ngFor"),
            span: AbsoluteSourceSpan::new(0, 5),
        };
        let result = parser.parse_template_bindings(key);

        assert!(result.errors.is_empty(), "Errors: {:?}", result.errors);
        assert_eq!(result.bindings.len(), 4);

        // Fourth: ngForTrackBy = trackByFn
        match &result.bindings[3] {
            TemplateBinding::Expression(expr) => {
                assert_eq!(expr.key.source.as_str(), "ngForTrackBy");
                assert!(expr.value.is_some());
            }
            _ => panic!("Expected expression binding"),
        }
    }

    #[test]
    fn test_parse_template_bindings_ngif_with_as() {
        // *ngIf="obs$ | async as result"
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "obs$ | async as result");
        let key = TemplateBindingIdentifier {
            source: Ident::from("ngIf"),
            span: AbsoluteSourceSpan::new(0, 4),
        };
        let result = parser.parse_template_bindings(key);

        assert!(result.errors.is_empty(), "Errors: {:?}", result.errors);
        assert_eq!(result.bindings.len(), 2);

        // First: ngIf = obs$ | async
        match &result.bindings[0] {
            TemplateBinding::Expression(expr) => {
                assert_eq!(expr.key.source.as_str(), "ngIf");
                assert!(expr.value.is_some());
                // The value should be a BindingPipe
                if let Some(ast_with_source) = &expr.value {
                    assert!(matches!(ast_with_source.ast, AngularExpression::BindingPipe(_)));
                }
            }
            _ => panic!("Expected expression binding"),
        }

        // Second: result = ngIf (variable binding from 'as')
        match &result.bindings[1] {
            TemplateBinding::Variable(var) => {
                assert_eq!(var.key.source.as_str(), "result");
                assert!(var.value.is_some());
                assert_eq!(var.value.as_ref().unwrap().source.as_str(), "ngIf");
            }
            _ => panic!("Expected variable binding"),
        }
    }

    #[test]
    fn test_parse_template_bindings_ngfor_index_as_i() {
        // *ngFor="let item of items; index as i"
        // This tests the case where a context variable (index) uses "as" to create an alias
        // Per TypeScript, this produces 4 bindings (not 5):
        // 1. ngFor (no value)
        // 2. let item (no value)
        // 3. ngForOf = items
        // 4. i = index (variable binding)
        // Note: We do NOT produce an ngForIndex expression binding - the `as` pattern
        // directly produces a variable binding with the original keyword as value.
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "let item of items; index as i");
        let key = TemplateBindingIdentifier {
            source: Ident::from("ngFor"),
            span: AbsoluteSourceSpan::new(0, 5),
        };
        let result = parser.parse_template_bindings(key);

        assert!(result.errors.is_empty(), "Errors: {:?}", result.errors);
        assert_eq!(result.bindings.len(), 4, "Bindings: {:?}", result.bindings);

        // First: ngFor (no value)
        match &result.bindings[0] {
            TemplateBinding::Expression(expr) => {
                assert_eq!(expr.key.source.as_str(), "ngFor");
                assert!(expr.value.is_none());
            }
            _ => panic!("Expected expression binding for ngFor"),
        }

        // Second: let item (no value)
        match &result.bindings[1] {
            TemplateBinding::Variable(var) => {
                assert_eq!(var.key.source.as_str(), "item");
                assert!(var.value.is_none());
            }
            _ => panic!("Expected variable binding for item"),
        }

        // Third: ngForOf = items
        match &result.bindings[2] {
            TemplateBinding::Expression(expr) => {
                assert_eq!(expr.key.source.as_str(), "ngForOf");
                assert!(expr.value.is_some());
            }
            _ => panic!("Expected expression binding for ngForOf"),
        }

        // Fourth: i = index (variable binding from 'as')
        // Per TypeScript, when `index as i` is parsed, we get a variable binding
        // with value="index" (the original keyword), NOT "ngForIndex".
        // The NgForOfContext class has a property `index`, not `ngForIndex`.
        match &result.bindings[3] {
            TemplateBinding::Variable(var) => {
                assert_eq!(var.key.source.as_str(), "i");
                assert!(var.value.is_some());
                // IMPORTANT: value is the original keyword "index", not "ngForIndex"
                assert_eq!(var.value.as_ref().unwrap().source.as_str(), "index");
            }
            _ => panic!("Expected variable binding for i"),
        }
    }

    // ========================================================================
    // Regex literal tests
    // ========================================================================

    #[test]
    fn test_parse_regex_literal() {
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "/pattern/gi");
        let result = parser.parse_simple_binding();
        assert!(matches!(result.ast, AngularExpression::RegularExpressionLiteral(_)));
        if let AngularExpression::RegularExpressionLiteral(regex) = result.ast {
            assert_eq!(regex.body.as_str(), "pattern");
            assert_eq!(regex.flags.as_ref().map(|f| f.as_str()), Some("gi"));
        }
    }

    #[test]
    fn test_parse_regex_without_flags() {
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "/abc/");
        let result = parser.parse_simple_binding();
        assert!(matches!(result.ast, AngularExpression::RegularExpressionLiteral(_)));
        if let AngularExpression::RegularExpressionLiteral(regex) = result.ast {
            assert_eq!(regex.body.as_str(), "abc");
            assert!(regex.flags.is_none());
        }
    }

    #[test]
    fn test_parse_regex_with_escape() {
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, r"/\d+/");
        let result = parser.parse_simple_binding();
        assert!(matches!(result.ast, AngularExpression::RegularExpressionLiteral(_)));
        if let AngularExpression::RegularExpressionLiteral(regex) = result.ast {
            assert_eq!(regex.body.as_str(), r"\d+");
        }
    }

    // ========================================================================
    // Error recovery tests
    // ========================================================================

    #[test]
    fn test_error_recovery_in_parenthesized_expr() {
        // Test that an error inside parentheses allows recovery
        // The parser should skip to ')' and continue parsing
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "(a.) + 1");
        let result = parser.parse_simple_binding();
        // Should produce an expression (with errors) but not panic
        assert!(!result.errors.is_empty()); // Should have an error
    }

    #[test]
    fn test_error_recovery_in_array_literal() {
        // Test error recovery in array literals
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "[1, , 3]");
        let result = parser.parse_simple_binding();
        // Should parse as an array despite the empty element
        assert!(matches!(result.ast, AngularExpression::LiteralArray(_)));
    }

    #[test]
    fn test_error_recovery_in_call() {
        // Test error recovery in function calls
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "foo(a.)");
        let result = parser.parse_simple_binding();
        // Should produce a call expression with errors
        assert!(!result.errors.is_empty());
    }

    #[test]
    fn test_error_recovery_at_semicolon() {
        // Test that skip() stops at semicolons
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "a.; b");
        let result = parser.parse_action();
        // Should parse as a chain with errors
        assert!(!result.errors.is_empty());
    }

    #[test]
    fn test_error_recovery_at_pipe() {
        // Test that skip() stops at pipe operators
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "a. | uppercase");
        let result = parser.parse_simple_binding();
        // Should have errors but still be parseable
        assert!(!result.errors.is_empty());
    }

    #[test]
    fn test_nested_error_recovery() {
        // Test error recovery in nested grouping constructs
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "f(a[.])");
        let result = parser.parse_simple_binding();
        // Should handle nested brackets with errors
        assert!(!result.errors.is_empty());
    }

    // ========================================================================
    // Assignment expression tests (action mode only)
    // ========================================================================

    #[test]
    fn test_parse_assignment_in_action() {
        // Simple assignment: a = b
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "a = b");
        let result = parser.parse_action();
        assert!(matches!(result.ast, AngularExpression::Binary(_)));
        if let AngularExpression::Binary(bin) = result.ast {
            assert_eq!(bin.operation, BinaryOperator::Assign);
            assert!(matches!(bin.left, AngularExpression::PropertyRead(_)));
            assert!(matches!(bin.right, AngularExpression::PropertyRead(_)));
        }
    }

    #[test]
    fn test_parse_property_assignment_in_action() {
        // Property assignment: a.b = c
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "a.b = c");
        let result = parser.parse_action();
        assert!(matches!(result.ast, AngularExpression::Binary(_)));
        if let AngularExpression::Binary(bin) = result.ast {
            assert_eq!(bin.operation, BinaryOperator::Assign);
            assert!(matches!(bin.left, AngularExpression::PropertyRead(_)));
        }
    }

    #[test]
    fn test_parse_keyed_assignment_in_action() {
        // Keyed assignment: a[b] = c
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "a[b] = c");
        let result = parser.parse_action();
        assert!(matches!(result.ast, AngularExpression::Binary(_)));
        if let AngularExpression::Binary(bin) = result.ast {
            assert_eq!(bin.operation, BinaryOperator::Assign);
            assert!(matches!(bin.left, AngularExpression::KeyedRead(_)));
        }
    }

    #[test]
    fn test_parse_compound_assignment_in_action() {
        // Compound assignment: a += b
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "a += b");
        let result = parser.parse_action();
        assert!(matches!(result.ast, AngularExpression::Binary(_)));
        if let AngularExpression::Binary(bin) = result.ast {
            assert_eq!(bin.operation, BinaryOperator::AddAssign);
        }
    }

    #[test]
    fn test_parse_nullish_coalescing_assignment() {
        // Nullish coalescing assignment: a.b ??= c
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "a.b ??= c");
        let result = parser.parse_action();
        assert!(matches!(result.ast, AngularExpression::Binary(_)));
        if let AngularExpression::Binary(bin) = result.ast {
            assert_eq!(bin.operation, BinaryOperator::NullishCoalescingAssign);
        }
    }

    #[test]
    fn test_parse_or_assignment() {
        // Logical OR assignment: a[b] ||= c
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "a[b] ||= c");
        let result = parser.parse_action();
        assert!(matches!(result.ast, AngularExpression::Binary(_)));
        if let AngularExpression::Binary(bin) = result.ast {
            assert_eq!(bin.operation, BinaryOperator::OrAssign);
        }
    }

    #[test]
    fn test_assignment_not_allowed_in_binding() {
        // Assignment should not be allowed in simple binding
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "a = b");
        let result = parser.parse_simple_binding();
        // Should have errors - bindings cannot contain assignments
        assert!(!result.errors.is_empty());
    }

    #[test]
    fn test_safe_property_assignment_error() {
        // Safe property access with assignment should error
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "a?.b = c");
        let result = parser.parse_action();
        // Should have an error about ?. in assignment
        assert!(!result.errors.is_empty());
    }

    #[test]
    fn test_chain_with_assignment() {
        // Multiple expressions with semicolons: a = 1; b = 2
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "a = 1; b = 2");
        let result = parser.parse_action();
        assert!(matches!(result.ast, AngularExpression::Chain(_)));
        if let AngularExpression::Chain(chain) = result.ast {
            assert_eq!(chain.expressions.len(), 2);
            assert!(matches!(chain.expressions[0], AngularExpression::Binary(_)));
            assert!(matches!(chain.expressions[1], AngularExpression::Binary(_)));
        }
    }

    // ========================================================================
    // Comment stripping tests
    // ========================================================================

    #[test]
    fn test_comment_stripping_single_line() {
        // Comments should be stripped: a // comment
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "a // comment");
        let result = parser.parse_simple_binding();
        assert!(result.errors.is_empty());
        assert!(matches!(result.ast, AngularExpression::PropertyRead(_)));
    }

    #[test]
    fn test_comment_stripping_preserves_expression() {
        // Expression before comment should be preserved: a + b // comment
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "a + b // plus operation");
        let result = parser.parse_simple_binding();
        assert!(result.errors.is_empty());
        assert!(matches!(result.ast, AngularExpression::Binary(_)));
    }

    #[test]
    fn test_comment_stripping_in_string_ignored() {
        // Slashes inside strings should not be treated as comments
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "'http://example.com'");
        let result = parser.parse_simple_binding();
        assert!(result.errors.is_empty());
        assert!(matches!(result.ast, AngularExpression::LiteralPrimitive(_)));
        if let AngularExpression::LiteralPrimitive(lit) = result.ast {
            if let LiteralValue::String(s) = &lit.value {
                assert_eq!(s.as_str(), "http://example.com");
            } else {
                panic!("Expected string literal");
            }
        }
    }

    #[test]
    fn test_comment_stripping_double_quote_string() {
        // Double-quoted strings should also preserve //
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "\"http://example.com\"");
        let result = parser.parse_simple_binding();
        assert!(result.errors.is_empty());
    }

    #[test]
    fn test_no_comment_without_double_slash() {
        // Single slash should not trigger comment stripping
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "a / b");
        let result = parser.parse_simple_binding();
        assert!(result.errors.is_empty());
        assert!(matches!(result.ast, AngularExpression::Binary(_)));
    }

    #[test]
    fn test_comment_at_start_produces_empty() {
        // Comment at the start should produce empty expression
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "// just a comment");
        let result = parser.parse_simple_binding();
        // Empty input after stripping should produce EmptyExpr
        assert!(matches!(result.ast, AngularExpression::Empty(_)));
    }

    // ========================================================================
    // Interpolation validation tests
    // ========================================================================

    #[test]
    fn test_interpolation_in_binding_produces_error() {
        // {{ }} in binding expression should produce an error
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "{{name}}");
        let result = parser.parse_simple_binding();
        assert!(!result.errors.is_empty());
        assert!(result.errors[0].msg.contains("interpolation"));
    }

    #[test]
    fn test_interpolation_in_action_produces_error() {
        // {{ }} in action expression should also produce an error
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "{{onClick()}}");
        let result = parser.parse_action();
        assert!(!result.errors.is_empty());
        assert!(result.errors[0].msg.contains("interpolation"));
    }

    #[test]
    fn test_interpolation_in_string_ignored() {
        // {{ }} inside strings should not trigger the error
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "'{{name}}'");
        let result = parser.parse_simple_binding();
        // Should not produce interpolation error (the expression is valid - it's a string literal)
        let has_interpolation_error = result.errors.iter().any(|e| e.msg.contains("interpolation"));
        assert!(!has_interpolation_error);
    }

    #[test]
    fn test_no_interpolation_error_for_regular_braces() {
        // Single braces should not trigger interpolation error
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "{a: 1}");
        let result = parser.parse_simple_binding();
        // Should not have interpolation error
        let has_interpolation_error = result.errors.iter().any(|e| e.msg.contains("interpolation"));
        assert!(!has_interpolation_error);
    }

    #[test]
    fn test_interpolation_error_with_expression_inside() {
        // Interpolation with expression: {{a + b}}
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "{{a + b}}");
        let result = parser.parse_simple_binding();
        assert!(!result.errors.is_empty());
        assert!(result.errors[0].msg.contains("interpolation"));
    }

    #[test]
    fn test_incomplete_interpolation_no_error() {
        // Incomplete interpolation {{ without }} should not trigger interpolation error
        let allocator = Allocator::default();
        let parser = Parser::new(&allocator, "{{name");
        let result = parser.parse_simple_binding();
        // Should not have interpolation error (no closing }})
        let has_interpolation_error = result.errors.iter().any(|e| e.msg.contains("interpolation"));
        assert!(!has_interpolation_error);
    }
}
