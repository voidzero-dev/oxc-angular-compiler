//! Ported from `@angular/compiler`, `src/typecheck/ops/codegen.ts`.

use oxc_angular_binder::changes::{Change, Changes};
use oxc_angular_binder::offsets::SourceRange;

use crate::comments::{CommentTriviaType, ExpressionIdentifier};
use crate::expression::{Precedence, wrap_literal_map};

/// The comments that follow the text of an expression.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[must_use]
pub struct Comments {
    /// The expression's location information.
    pub span: Option<SourceRange>,
    /// The expression's identifier.
    pub identifier: Option<(ExpressionIdentifier, Option<u32>)>,
    /// Whether the type checker should ignore diagnostics coming from this expression.
    pub ignores_diagnostics: bool,
    /// The number of the variable that the expression is, if this use of it was the one that
    /// declared it. See [`ExpressionResolver::wrapped`](crate::expression::ExpressionResolver).
    pub declared_variable: Option<u32>,
}

impl Comments {
    /// No comments.
    pub const NONE: Self =
        Self { span: None, identifier: None, ignores_diagnostics: false, declared_variable: None };

    /// The comment with the parse span of a node.
    pub fn of_span(span: SourceRange) -> Self {
        Self { span: Some(span), ..Self::NONE }
    }

    /// Appends the comments to `out`, in upstream's order.
    pub fn push_to(self, out: &mut String) {
        if let Some((identifier, id)) = self.identifier {
            out.push_str(" /*");
            out.push_str(CommentTriviaType::ExpressionTypeIdentifier.as_str());
            out.push(':');
            out.push_str(identifier.as_str());
            if let Some(id) = id {
                out.push(':');
                push_number(out, id);
            }
            out.push_str("*/");
        }
        if self.ignores_diagnostics {
            out.push_str(" /*");
            out.push_str(CommentTriviaType::Diagnostic.as_str());
            out.push_str(":ignore*/");
        }
        if let Some(span) = self.span {
            push_span(out, span);
        }
    }
}

/// Appends the comment with a parse span to `out`.
pub(crate) fn push_span(out: &mut String, span: SourceRange) {
    out.push_str(" /*");
    push_offset(out, span.start);
    out.push(',');
    push_offset(out, span.end);
    out.push_str("*/");
}

/// An empty buffer for a statement or a part of it. Few are longer, so it seldom has to grow.
pub(crate) fn statement_buffer() -> String {
    String::with_capacity(96)
}

/// Upstream's offsets can be -1, which is `u32::MAX` here.
fn push_offset(out: &mut String, offset: u32) {
    if offset.cast_signed() < 0 {
        out.push('-');
    }
    push_number(out, offset.cast_signed().unsigned_abs());
}

/// Appends a decimal number to `out`.
pub(crate) fn push_number(out: &mut String, mut number: u32) {
    let mut digits = ['0'; 10];
    let mut start = digits.len();
    loop {
        start -= 1;
        digits[start] = char::from_digit(number % 10, 10).unwrap_or_default();
        number /= 10;
        if number == 0 {
            break;
        }
    }
    out.extend(&digits[start..]);
}

/// Appends a string value to `out`, in quotes and with relevant characters escaped, as
/// `JSON.stringify` does.
pub(crate) fn push_quoted(out: &mut String, value: &str) {
    out.push('"');
    if value.bytes().all(|byte| (b' '..=b'~').contains(&byte) && byte != b'"' && byte != b'\\') {
        out.push_str(value);
    } else {
        push_escaped(out, value);
    }
    out.push('"');
}

fn push_escaped(out: &mut String, value: &str) {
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
            Ok(c) if c < ' ' => push_escape(out, c as u16),
            Ok(c) => out.push(c),
            Err(error) => push_escape(out, error.unpaired_surrogate()),
        }
    }
}

fn push_escape(out: &mut String, unit: u16) {
    out.push_str("\\u");
    let digit = |shift: u32| char::from_digit(u32::from(unit) >> shift & 0xf, 16);
    out.extend([12, 8, 4, 0].map(|shift| digit(shift).unwrap_or_default()));
}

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
    comments: Comments,
}

impl TcbExpr {
    /// An expression without comments.
    pub fn new(source: impl Into<String>) -> Self {
        Self::with_comments(source.into(), Comments::NONE)
    }

    /// An expression with comments.
    pub(crate) fn with_comments(source: String, comments: Comments) -> Self {
        Self { source, comments }
    }

    /// Wraps a string value in quotes and escapes relevant characters, as `JSON.stringify` does.
    pub fn quote_and_escape(value: &str) -> String {
        let mut out = String::with_capacity(value.len() + 2);
        push_quoted(&mut out, value);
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

    /// The comments that follow the source.
    pub(crate) fn comments(&self) -> Comments {
        self.comments
    }

    /// Appends the expression's current state to `out`.
    pub fn print_to(&self, out: &mut String) {
        out.push_str(&self.source);
        self.comments.push_to(out);
    }

    /// The printed expression in the buffer of its source, to append to.
    #[must_use]
    pub fn into_string(mut self) -> String {
        self.comments.push_to(&mut self.source);
        self.source
    }

    /// Adds a synthetic comment to the expression that represents the parse span of the provided
    /// node. This comment can later be retrieved as trivia of a node to recover original source
    /// locations.
    pub fn add_parse_span_info(mut self, span: SourceRange) -> Self {
        self.comments.span = Some(span);
        self
    }

    /// Marks the expression to be ignored for diagnostics.
    pub fn mark_ignore_diagnostics(mut self) -> Self {
        self.comments.ignores_diagnostics = true;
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

    /// The expression as a statement, see [`wrap_literal_map`].
    pub(crate) fn into_statement(self) -> Self {
        if !self.source.starts_with("{ ") {
            return self;
        }
        let mut source = self.into_string();
        wrap_literal_map(&mut source, 0);
        Self::new(source)
    }

    /// Tags the expression with an identifier.
    pub fn add_expression_identifier(
        mut self,
        identifier: ExpressionIdentifier,
        id: Option<u32>,
    ) -> Self {
        self.comments.identifier = Some((identifier, id));
        self
    }
}

/// A printed condition that narrows types.
#[derive(Clone, Debug)]
pub(crate) struct Guard {
    /// The condition with its comments.
    pub(crate) source: String,
    /// How it binds as an operand.
    pub(crate) precedence: Precedence,
}

impl Guard {
    /// Joins the guards with `operator`, if there are any.
    pub(crate) fn join(
        mut guards: Vec<Self>,
        operator: Precedence,
        changes: Changes,
    ) -> Option<Self> {
        if guards.len() < 2 {
            return guards.pop();
        }
        let mut source = String::new();
        push_guards(&mut source, guards.iter(), operator, changes);
        Some(Self { source, precedence: operator })
    }
}

/// Appends guards with `operator` between them to `out`: `((a) && (b)) && (c)`.
///
/// Before [`Change::OperandsAsText`], only those that need parentheses have them. The comments of
/// the last one also belong to the whole condition if it has none: then an error at the condition
/// is ignored.
pub(crate) fn push_guards<'g>(
    out: &mut String,
    mut guards: impl ExactSizeIterator<Item = &'g Guard>,
    operator: Precedence,
    changes: Changes,
) {
    let separator = if operator == Precedence::Or { " || " } else { " && " };
    let is_text = changes.has(Change::OperandsAsText);
    let Some(first) = guards.next() else { return };
    // Each further operand puts those before it in parentheses.
    let count = if is_text {
        guards.len()
    } else {
        usize::from(guards.len() > 0 && first.precedence.is_wrapped_before(operator))
    };
    for _ in 0..count {
        out.push('(');
    }
    out.push_str(&first.source);
    for (index, guard) in guards.enumerate() {
        if index < count {
            out.push(')');
        }
        out.push_str(separator);
        let is_wrapped = is_text || guard.precedence.is_wrapped_behind(operator);
        if is_wrapped {
            out.push('(');
        }
        out.push_str(&guard.source);
        if is_wrapped {
            out.push(')');
        }
    }
}

/// The name of a variable of the block, or what stands for it while it is being declared.
///
/// This is all that an operation returns: upstream clears the comments of its result before it is
/// used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TcbIdentifier {
    /// A variable, `_t1`.
    Variable(u32),
    /// Value used to break a circular reference between operations.
    ///
    /// The expression is a non-null assertion of the null value (in TypeScript, the expression
    /// `null!`). This construction will infer the least narrow type for whatever it's assigned to.
    CircularFallback,
}

impl TcbIdentifier {
    /// Appends the expression to `out`.
    pub fn push_to(self, out: &mut String) {
        match self {
            Self::Variable(id) => {
                out.push_str("_t");
                push_number(out, id);
            }
            Self::CircularFallback => out.push_str("null!"),
        }
    }
}

impl From<TcbIdentifier> for TcbExpr {
    fn from(identifier: TcbIdentifier) -> Self {
        let mut source = String::new();
        identifier.push_to(&mut source);
        Self::new(source)
    }
}

/// Declares a variable with a specific type.
///
/// * `identifier` - Identifier used to refer to the variable.
/// * `ty` - Type that the variable should be initialized to.
pub fn declare_variable(identifier: &TcbExpr, ty: TcbExpr) -> TcbExpr {
    let ty = ty.add_expression_identifier(ExpressionIdentifier::VariableAsExpression, None);
    let mut source = String::with_capacity(ty.source.len() + 48);
    source.push_str("var ");
    identifier.print_to(&mut source);
    source.push_str(" = null! as ");
    ty.print_to(&mut source);
    TcbExpr::new(source)
}

/// Appends the start of the declaration of a variable, up to its value, to `out`: `var _t1 = `.
/// `comments` follow the name.
pub(crate) fn push_var(out: &mut String, id: TcbIdentifier, comments: Comments) {
    out.push_str("var ");
    id.push_to(out);
    comments.push_to(out);
    out.push_str(" = ");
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
