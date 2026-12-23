//! Ported from `@angular/compiler`, `src/typecheck/ops/codegen.ts`.

use std::fmt::Write;

use oxc_angular_binder::offsets::SourceRange;

use crate::comments::{CommentTriviaType, ExpressionIdentifier};

/// Represents an expression generated within a type check block.
///
/// The comments are kept as values and written when the expression is printed. The methods take
/// the expression by value, where upstream changes the object. To build a larger expression from
/// this one, use [`into_string`](Self::into_string) and append to the result: that keeps the
/// buffer, so a chain such as `a.b.c()` is written once and not once per link.
#[derive(Clone, Debug, PartialEq, Eq)]
#[must_use]
pub struct TcbExpr {
    source: String,
    /// The expression's location information.
    span: Option<SourceRange>,
    /// The expression's identifier.
    identifier: Option<(ExpressionIdentifier, Option<u32>)>,
    /// Whether the type checker should ignore diagnostics coming from this expression.
    ignores_diagnostics: bool,
}

impl TcbExpr {
    /// An expression without comments.
    pub fn new(source: impl Into<String>) -> Self {
        Self { source: source.into(), span: None, identifier: None, ignores_diagnostics: false }
    }

    /// Wraps a string value in quotes and escapes relevant characters, as `JSON.stringify` does.
    pub fn quote_and_escape(value: &str) -> String {
        let mut out = String::with_capacity(value.len() + 2);
        out.push('"');
        // A string can have a lone surrogate, which needs the detour over the units.
        for c in char::decode_utf16(oxc_angular_compiler::encode_utf16(value)) {
            match c {
                Ok('"') => out.push_str("\\\""),
                Ok('\\') => out.push_str("\\\\"),
                Ok('\u{8}') => out.push_str("\\b"),
                Ok('\u{c}') => out.push_str("\\f"),
                Ok('\n') => out.push_str("\\n"),
                Ok('\r') => out.push_str("\\r"),
                Ok('\t') => out.push_str("\\t"),
                Ok(c) if c < ' ' => push_escape(&mut out, c as u16),
                Ok(c) => out.push(c),
                Err(error) => push_escape(&mut out, error.unpaired_surrogate()),
            }
        }
        out.push('"');
        out
    }

    /// The text without the comments of the expression itself (`print(true)`).
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Converts the expression's current state to a string.
    #[must_use]
    pub fn print(&self) -> String {
        let mut out = String::with_capacity(self.source.len() + 32);
        self.print_to(&mut out);
        out
    }

    /// Appends the expression's current state to `out`.
    pub fn print_to(&self, out: &mut String) {
        out.push_str(&self.source);
        self.push_comments(out);
    }

    /// The printed expression in the buffer of its source, to append to.
    #[must_use]
    pub fn into_string(mut self) -> String {
        let mut out = std::mem::take(&mut self.source);
        self.push_comments(&mut out);
        out
    }

    /// Adds a synthetic comment to the expression that represents the parse span of the provided
    /// node. This comment can later be retrieved as trivia of a node to recover original source
    /// locations.
    pub fn add_parse_span_info(mut self, span: SourceRange) -> Self {
        self.span = Some(span);
        self
    }

    /// Marks the expression to be ignored for diagnostics.
    pub fn mark_ignore_diagnostics(mut self) -> Self {
        self.ignores_diagnostics = true;
        self
    }

    /// Wraps the expression in parenthesis such that inserted span comments become attached to the
    /// proper node.
    pub fn wrap_for_type_checker(self) -> Self {
        let mut source = self.into_string();
        source.insert(0, '(');
        source.push(')');
        Self::new(source)
    }

    /// Tags the expression with an identifier.
    pub fn add_expression_identifier(
        mut self,
        identifier: ExpressionIdentifier,
        id: Option<u32>,
    ) -> Self {
        self.identifier = Some((identifier, id));
        self
    }

    /// Writes the comments in upstream's order. Its spans can be -1, which is `u32::MAX` here.
    fn push_comments(&self, out: &mut String) {
        if let Some((identifier, id)) = self.identifier {
            out.push_str(" /*");
            out.push_str(CommentTriviaType::ExpressionTypeIdentifier.as_str());
            out.push(':');
            out.push_str(identifier.as_str());
            if let Some(id) = id {
                push(out, format_args!(":{id}"));
            }
            out.push_str("*/");
        }
        if self.ignores_diagnostics {
            out.push_str(" /*");
            out.push_str(CommentTriviaType::Diagnostic.as_str());
            out.push_str(":ignore*/");
        }
        if let Some(SourceRange { start, end }) = self.span {
            push(out, format_args!(" /*{},{}*/", start.cast_signed(), end.cast_signed()));
        }
    }
}

fn push(out: &mut String, text: std::fmt::Arguments<'_>) {
    // Writing to a string cannot fail.
    let _ = out.write_fmt(text);
}

fn push_escape(out: &mut String, unit: u16) {
    push(out, format_args!("\\u{unit:04x}"));
}

/// Declares a variable with a specific type.
///
/// * `identifier` - Identifier used to refer to the variable.
/// * `ty` - Type that the variable should be initialized to.
pub fn declare_variable(identifier: &TcbExpr, ty: TcbExpr) -> TcbExpr {
    let ty = ty.add_expression_identifier(ExpressionIdentifier::VariableAsExpression, None);
    let mut source = String::from("var ");
    identifier.print_to(&mut source);
    source.push_str(" = null! as ");
    ty.print_to(&mut source);
    TcbExpr::new(source)
}

/// Writes expressions as a block of statements, each on its own line or, for `is_single_line`,
/// each followed by a space.
pub fn push_statements_block(out: &mut String, expressions: &[TcbExpr], is_single_line: bool) {
    for expression in expressions {
        expression.print_to(out);
        out.push(';');
        out.push(if is_single_line { ' ' } else { '\n' });
    }
}
