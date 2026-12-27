//! Ported from `@angular/compiler`, `src/typecheck/expression.ts`.
//!
//! Upstream makes a `TcbExpr` for each node and prints it into that of its parent, which copies
//! the text of a node once per level. Here all nodes append to one buffer. A node returns its own
//! comments and does not write them, because its parent can put them in parentheses first.

use oxc_angular_binder::changes::{Change, Changes};
use oxc_angular_binder::offsets::OffsetMap;
use oxc_angular_compiler::AngularExpression;
use oxc_angular_compiler::ast::expression::{
    AbsoluteSourceSpan, ArrowFunction, ArrowFunctionParameter, Binary, BinaryOperator, Call,
    LiteralMap, LiteralMapKey, LiteralValue, PropertyRead, SafeKeyedRead, SafePropertyRead,
    TemplateLiteral,
};
use oxc_angular_compiler::output::emitter::format_number_like_js;

use crate::api::TypeCheckingConfig;
use crate::ops::codegen::{Comments, push_quoted, push_span};

/// Translates the nodes that stand for something in the template, such as a variable
/// (`maybeResolve`).
pub trait ExpressionResolver<'t, 'a> {
    /// Appends the translation of `ast` to `out`, and returns its comments. For a node that is not
    /// special it returns `None` and appends nothing.
    fn resolve(&mut self, ast: &'t AngularExpression<'a>, out: &mut String) -> Option<Comments>;

    /// Tells that a translation with these comments was put in parentheses, comments included.
    ///
    /// This matters for a variable if its use is also what made upstream declare it, which
    /// [`Comments::declared_variable`] says. Upstream then gave the object that it keeps for the
    /// variable, and `wrapForTypeChecker` of [`crate::ops::codegen::TcbExpr`] changes that object.
    /// From then on the variable is written with the parentheses and the span of this use:
    /// `(_t1 /*3,7*/)`.
    fn wrapped(&mut self, comments: Comments);
}

/// Converts an expression directly, without going through an intermediate `Expression` AST
/// (`astToTcbExpr`): appends its text to `out`, and returns its comments.
///
/// `resolver` is asked first for each node. `offsets` are those of the template or of the host
/// element, whichever has the expression.
pub(crate) fn push_tcb_expr<'t, 'a>(
    ast: &'t AngularExpression<'a>,
    out: &mut String,
    resolver: &mut dyn ExpressionResolver<'t, 'a>,
    config: &TypeCheckingConfig,
    offsets: &OffsetMap,
) -> Comments {
    TcbExprTranslator { resolver, config, offsets }.translate(ast, out)
}

/// Wraps what `out` has from `start` on if that is an object literal, for a place where it would be
/// a block. It has no parentheses in the versions before [`Change::ParenthesizedLiteralMaps`], in
/// which TypeScript adds these.
pub(crate) fn wrap_literal_map(out: &mut String, start: usize) {
    if out[start..].starts_with("{ ") {
        out.insert(start, '(');
        out.push(')');
    }
}

/// `ast` without the parentheses that are not there before [`Change::ParenthesizedExpressions`].
fn without_dropped_parentheses<'t, 'a>(
    mut ast: &'t AngularExpression<'a>,
    changes: Changes,
) -> &'t AngularExpression<'a> {
    if !changes.has(Change::ParenthesizedExpressions) {
        while let AngularExpression::ParenthesizedExpression(parenthesized) = ast {
            ast = &parenthesized.expression;
        }
    }
    ast
}

/// The `[]` that a variable gets as [`TypeCheckingConfig::bare_empty_arrays`] says, if `ast` is that
/// with or without parentheses.
pub(crate) fn bare_empty_array<'t, 'a>(
    mut ast: &'t AngularExpression<'a>,
    config: &TypeCheckingConfig,
) -> Option<&'t AngularExpression<'a>> {
    // It is `([] as any)` otherwise.
    if !config.bare_empty_arrays || !config.strict_literal_types {
        return None;
    }
    while let AngularExpression::ParenthesizedExpression(parenthesized) = ast {
        ast = &parenthesized.expression;
    }
    matches!(ast, AngularExpression::LiteralArray(array) if array.expressions.is_empty())
        .then_some(ast)
}

/// How the text of an expression binds as an operand.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Operand {
    /// It is a binary expression.
    Binary,
    /// It starts with an operator.
    Unary,
    /// `!`, `.` and `()` can follow it.
    LeftHandSide,
}

impl Operand {
    pub(crate) fn of(ast: &AngularExpression<'_>, changes: Changes) -> Self {
        match without_dropped_parentheses(ast, changes) {
            // These are written in parentheses.
            AngularExpression::Binary(ast)
                if ast.operation.is_assignment() && !changes.has(Change::AssignmentsAsBinary) =>
            {
                Self::LeftHandSide
            }
            AngularExpression::Binary(_)
            | AngularExpression::Interpolation(_)
            | AngularExpression::ArrowFunction(_) => Self::Binary,
            AngularExpression::PrefixNot(_)
            | AngularExpression::TypeofExpression(_)
            | AngularExpression::VoidExpression(_) => Self::Unary,
            _ => Self::LeftHandSide,
        }
    }
}

/// How strongly the operator of an expression binds, from weak to strong. Before
/// [`Change::OperandsAsText`], parentheses depend on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Precedence {
    /// `??`, an assignment, and also an arrow function.
    Lowest,
    /// `||`.
    Or,
    /// `&&`.
    And,
    /// `===` and its kind.
    Equality,
    /// Everything else. This includes what is written in parentheses.
    Other,
}

impl Precedence {
    pub(crate) fn of(ast: &AngularExpression<'_>, changes: Changes) -> Self {
        match without_dropped_parentheses(ast, changes) {
            AngularExpression::Binary(ast) => match ast.operation {
                BinaryOperator::Or => Self::Or,
                BinaryOperator::And => Self::And,
                BinaryOperator::Equal
                | BinaryOperator::NotEqual
                | BinaryOperator::StrictEqual
                | BinaryOperator::StrictNotEqual => Self::Equality,
                BinaryOperator::NullishCoalescing => Self::Lowest,
                operation if operation.is_assignment() => Self::Lowest,
                _ => Self::Other,
            },
            AngularExpression::ArrowFunction(_) => Self::Lowest,
            _ => Self::Other,
        }
    }

    /// Whether TypeScript puts an expression in parentheses to be the left operand of `operator`.
    pub(crate) fn is_wrapped_before(self, operator: Self) -> bool {
        self < operator
    }

    /// Whether TypeScript puts an expression in parentheses to be the right operand of `operator`.
    pub(crate) fn is_wrapped_behind(self, operator: Self) -> bool {
        self <= operator
    }
}

struct TcbExprTranslator<'r, 't, 'a> {
    resolver: &'r mut dyn ExpressionResolver<'t, 'a>,
    config: &'r TypeCheckingConfig,
    offsets: &'r OffsetMap,
}

impl<'t, 'a> TcbExprTranslator<'_, 't, 'a> {
    fn translate(&mut self, ast: &'t AngularExpression<'a>, out: &mut String) -> Comments {
        let ast = without_dropped_parentheses(ast, self.config.changes);
        // First attempt to let any custom resolution logic provide a translation for the given
        // node.
        match self.resolver.resolve(ast, out) {
            Some(comments) => comments,
            None => self.visit(ast, out),
        }
    }

    /// Translates a node and prints it with its comments.
    fn print(&mut self, ast: &'t AngularExpression<'a>, out: &mut String) {
        self.translate(ast, out).push_to(out);
    }

    /// Translates a node, wraps it for the type checker and prints it.
    fn print_wrapped(&mut self, ast: &'t AngularExpression<'a>, out: &mut String) {
        out.push('(');
        let comments = self.translate(ast, out);
        comments.push_to(out);
        out.push(')');
        self.resolver.wrapped(comments);
    }

    /// Translates a node and prints it, in parentheses if `is_wrapped`.
    fn print_operand(
        &mut self,
        ast: &'t AngularExpression<'a>,
        is_wrapped: bool,
        out: &mut String,
    ) {
        if is_wrapped {
            self.print_wrapped(ast, out);
        } else {
            self.print(ast, out);
        }
    }

    /// Prints nodes with commas between them.
    fn print_all(&mut self, asts: &'t [AngularExpression<'a>], out: &mut String) {
        for (index, ast) in asts.iter().enumerate() {
            if index > 0 {
                out.push_str(", ");
            }
            self.print(ast, out);
        }
    }

    fn span(&self, span: AbsoluteSourceSpan) -> Comments {
        Comments::of_span(self.offsets.absolute_span(span))
    }

    /// The span of `typeof` or `void` with its operand.
    fn prefixed_span(&self, span: AbsoluteSourceSpan, operand: &AngularExpression<'_>) -> Comments {
        let start = if self.config.changes.has(Change::SpansOfTypeofAndVoid) {
            span.start
        } else {
            operand.source_span().start
        };
        self.span(AbsoluteSourceSpan::new(start, span.end))
    }

    fn visit(&mut self, ast: &'t AngularExpression<'a>, out: &mut String) -> Comments {
        match ast {
            AngularExpression::Unary(ast) => {
                // Note that we don't need to guard against sequences like `+ +a` collapsing into
                // `++a`, because the parentheses always go around nested unary expressions.
                out.push('(');
                if ast.is_prefix {
                    out.push_str(ast.operator.as_str());
                }
                // There are parentheses in the expression, unless they were dropped.
                let operand = Operand::of(&ast.expr, self.config.changes);
                self.print_operand(&ast.expr, operand == Operand::Binary, out);
                if !ast.is_prefix {
                    out.push_str(ast.operator.as_str());
                }
                out.push(')');
                self.span(ast.source_span)
            }
            AngularExpression::Binary(ast)
                if ast.operation.is_assignment()
                    && !self.config.changes.has(Change::AssignmentsAsBinary) =>
            {
                self.visit_write(ast, out)
            }
            AngularExpression::Binary(ast) => {
                let is_wrapped = self.config.changes.has(Change::OperandsAsText)
                    && matches!(
                        ast.operation,
                        BinaryOperator::NullishCoalescing | BinaryOperator::Power
                    );
                if is_wrapped {
                    out.push('(');
                }
                // Upstream wraps the left side once both are translated.
                out.push('(');
                let left_comments = self.translate(&ast.left, out);
                left_comments.push_to(out);
                out.push_str(") ");
                out.push_str(ast.operation.as_str());
                out.push(' ');
                self.print_wrapped(&ast.right, out);
                self.resolver.wrapped(left_comments);
                if is_wrapped {
                    out.push(')');
                }
                self.span(ast.source_span)
            }
            AngularExpression::Chain(ast) => {
                out.push('(');
                self.print_all(&ast.expressions, out);
                out.push(')');
                self.span(ast.source_span)
            }
            AngularExpression::Conditional(ast) => {
                out.push('(');
                self.print(&ast.condition, out);
                out.push_str(" ? ");
                self.print(&ast.true_exp, out);
                out.push_str(" : ");
                // Wrap the last expression in parens so that the trailing parse span info is not
                // attributed to the whole conditional.
                // In the following example, the last source span comment (5,6) could be seen as the
                // trailing comment for _either_ the whole conditional expression _or_ just the
                // `falseExpr` that is immediately before it:
                // `conditional /*1,2*/ ? trueExpr /*3,4*/ : falseExpr /*5,6*/`
                // This should be instead be
                // `conditional /*1,2*/ ? trueExpr /*3,4*/ : (falseExpr /*5,6*/)`
                self.print_wrapped(&ast.false_exp, out);
                out.push(')');
                self.span(ast.source_span)
            }
            // Upstream throws: a resolver translates these.
            AngularExpression::ImplicitReceiver(_)
            | AngularExpression::ThisReceiver(_)
            | AngularExpression::BindingPipe(_) => Comments::NONE,
            AngularExpression::RegularExpressionLiteral(ast) => {
                out.push_str("(/");
                out.push_str(&ast.body);
                out.push('/');
                out.push_str(ast.flags.as_deref().unwrap_or_default());
                out.push(')');
                Comments::NONE
            }
            AngularExpression::Interpolation(ast) => {
                out.push_str("\"\" + ");
                for (index, expression) in ast.expressions.iter().enumerate() {
                    if index > 0 {
                        out.push_str(" + ");
                    }
                    self.print_wrapped(expression, out);
                }
                Comments::NONE
            }
            AngularExpression::KeyedRead(ast) => {
                self.print_receiver(&ast.receiver, out);
                out.push('[');
                self.print(&ast.key, out);
                out.push(']');
                self.span(ast.source_span)
            }
            AngularExpression::LiteralArray(ast) => {
                let is_strict = self.config.strict_literal_types;
                out.push_str(if is_strict { "[" } else { "([" });
                self.print_all(&ast.expressions, out);
                out.push_str(if is_strict { "]" } else { "] as any)" });
                self.span(ast.source_span)
            }
            AngularExpression::LiteralMap(ast) => self.visit_literal_map(ast, out),
            AngularExpression::LiteralPrimitive(ast) => {
                match &ast.value {
                    LiteralValue::Undefined => out.push_str("undefined"),
                    LiteralValue::Null => out.push_str("null"),
                    LiteralValue::String(value) => push_quoted(out, value),
                    LiteralValue::Number(value) => out.push_str(&format_number_like_js(*value)),
                    LiteralValue::Boolean(value) => {
                        out.push_str(if *value { "true" } else { "false" });
                    }
                }
                self.span(ast.source_span)
            }
            AngularExpression::NonNullAssert(ast) => {
                self.print_wrapped(&ast.expression, out);
                out.push('!');
                self.span(ast.source_span)
            }
            AngularExpression::PrefixNot(ast) => {
                out.push('!');
                self.print_wrapped(&ast.expression, out);
                self.span(ast.source_span)
            }
            AngularExpression::TypeofExpression(ast) => {
                out.push_str("typeof ");
                self.print_wrapped(&ast.expression, out);
                self.prefixed_span(ast.source_span, &ast.expression)
            }
            AngularExpression::VoidExpression(ast) => {
                out.push_str("void ");
                self.print_wrapped(&ast.expression, out);
                self.prefixed_span(ast.source_span, &ast.expression)
            }
            AngularExpression::PropertyRead(ast) => {
                let is_wrapped = !self.config.changes.has(Change::DeepSafeNavigationChains)
                    || !self.is_strict_safe_navigation_chain(&ast.receiver);
                if is_wrapped {
                    out.push('(');
                }
                self.print_property_access(ast, out);
                if is_wrapped {
                    out.push(')');
                }
                self.span(ast.source_span)
            }
            AngularExpression::SafePropertyRead(ast) => self.visit_safe_property_read(ast, out),
            AngularExpression::SafeKeyedRead(ast) => self.visit_safe_keyed_read(ast, out),
            AngularExpression::Call(ast) => self.visit_call(ast, out),
            AngularExpression::SafeCall(ast) => {
                let args = self.print_apart(&ast.args, out);
                let kind = self.safe_call_kind(|| ve_will_infer_any_for(&ast.receiver));
                out.push_str(kind.start());
                self.print_wrapped(&ast.receiver, out);
                kind.push_end(&args, out);
                self.span(ast.source_span)
            }
            AngularExpression::TemplateLiteral(ast) => {
                self.print_template_literal(ast, out);
                Comments::NONE
            }
            AngularExpression::TaggedTemplateLiteral(ast) => {
                self.print(&ast.tag, out);
                self.print_template_literal(&ast.template, out);
                Comments::NONE
            }
            AngularExpression::ParenthesizedExpression(ast) => {
                // Upstream makes a new expression here and does not wrap the old one.
                out.push('(');
                self.print(&ast.expression, out);
                out.push(')');
                Comments::NONE
            }
            AngularExpression::SpreadElement(ast) => {
                out.push_str("...");
                self.print_wrapped(&ast.expression, out);
                self.span(ast.source_span)
            }
            AngularExpression::Empty(ast) => {
                out.push_str("undefined");
                self.span(ast.source_span)
            }
            AngularExpression::ArrowFunction(ast) => self.visit_arrow_function(ast, out),
        }
    }

    /// Prints an assignment as `PropertyWrite` and `KeyedWrite`, which were nodes of their own.
    fn visit_write(&mut self, ast: &'t Binary<'a>, out: &mut String) -> Comments {
        let comments = self.span(ast.source_span);
        out.push('(');
        match &ast.left {
            AngularExpression::PropertyRead(left) => {
                // TypeScript reports assignment errors on the entire lvalue expression. Annotate the
                // lvalue of the assignment with the span of the write, which includes receivers.
                out.push('(');
                self.print_property_access(left, out);
                out.push(')');
                comments.push_to(out);
            }
            AngularExpression::KeyedRead(left) => {
                self.print_receiver(&left.receiver, out);
                out.push('[');
                self.print(&left.key, out);
                out.push(']');
            }
            left => self.print(left, out),
        }
        out.push(' ');
        out.push_str(ast.operation.as_str());
        out.push(' ');
        self.print_wrapped(&ast.right, out);
        out.push(')');
        comments
    }

    /// Prints a receiver, wrapped unless it is part of a safe navigation chain.
    fn print_receiver(&mut self, receiver: &'t AngularExpression<'a>, out: &mut String) {
        if self.is_strict_safe_navigation_chain(receiver) {
            self.print(receiver, out);
        } else {
            self.print_wrapped(receiver, out);
        }
    }

    /// Prints `receiver.name` with the span of the name.
    fn print_property_access(&mut self, ast: &'t PropertyRead<'a>, out: &mut String) {
        self.print_receiver(&ast.receiver, out);
        out.push('.');
        out.push_str(&ast.name);
        push_span(out, self.offsets.absolute_span(ast.name_span));
    }

    fn visit_literal_map(&mut self, ast: &'t LiteralMap<'a>, out: &mut String) -> Comments {
        let is_strict = self.config.strict_literal_types;
        let is_wrapped = self.config.changes.has(Change::ParenthesizedLiteralMaps);
        out.push_str(if is_wrapped || !is_strict { "({ " } else { "{ " });
        for (index, (key, value)) in ast.keys.iter().zip(&ast.values).enumerate() {
            if index > 0 {
                out.push_str(", ");
            }
            match key {
                LiteralMapKey::Property(key) => {
                    push_quoted(out, &key.key);
                    if self.config.changes.has(Change::LiteralMapKeySpans) {
                        push_span(out, self.offsets.absolute_span(key.source_span));
                    }
                    out.push_str(": ");
                }
                LiteralMapKey::Spread(_) => out.push_str("..."),
            }
            self.print(value, out);
        }
        out.push_str(if is_strict { " }" } else { " } as any" });
        let comments = self.span(ast.source_span);
        if !is_wrapped {
            out.push_str(if is_strict { "" } else { ")" });
            return comments;
        }
        comments.push_to(out);
        out.push(')');
        Comments::NONE
    }

    fn visit_safe_property_read(
        &mut self,
        ast: &'t SafePropertyRead<'a>,
        out: &mut String,
    ) -> Comments {
        let (start, access, end) = if self.config.strict_safe_navigation_types {
            if self.config.changes.has(Change::NativeSafeNavigation) {
                ("", "?.", "")
            } else {
                ("(0 as any ? ", "!.", " : undefined)")
            }
        } else if ve_will_infer_any_for(&ast.receiver) {
            ("(", " as any).", "")
        } else {
            ("(", "!.", " as any)")
        };
        out.push_str(start);
        self.print_wrapped(&ast.receiver, out);
        out.push_str(access);
        out.push_str(&ast.name);
        // It had no span after `(a as any)` at first.
        if access != " as any)." || self.config.changes.has(Change::OperandsAsText) {
            push_span(out, self.offsets.absolute_span(ast.name_span));
        }
        out.push_str(end);
        self.span(ast.source_span)
    }

    fn visit_safe_keyed_read(&mut self, ast: &'t SafeKeyedRead<'a>, out: &mut String) -> Comments {
        // The last one is what follows the access with its own span.
        let (start, access, end) = if self.config.strict_safe_navigation_types {
            if self.config.changes.has(Change::NativeSafeNavigation) {
                ("", "?.[", None)
            } else {
                ("(0 as any ? ", "![", Some(" : undefined)"))
            }
        } else if ve_will_infer_any_for(&ast.receiver) {
            ("(", " as any)[", None)
        } else {
            ("(", "![", Some(" as any)"))
        };
        out.push_str(start);
        self.print_wrapped(&ast.receiver, out);
        out.push_str(access);
        self.print(&ast.key, out);
        out.push(']');
        let comments = self.span(ast.source_span);
        if let Some(end) = end {
            comments.push_to(out);
            out.push_str(end);
        }
        comments
    }

    fn visit_call(&mut self, ast: &'t Call<'a>, out: &mut String) -> Comments {
        let args = self.print_apart(&ast.args, out);
        let callee = without_dropped_parentheses(&ast.receiver, self.config.changes);

        // `ve_will_infer_any_for` is true for each `Call`.
        let is_safe = matches!(
            callee,
            AngularExpression::SafePropertyRead(_) | AngularExpression::SafeKeyedRead(_)
        );
        let kind = if is_safe { self.safe_call_kind(|| true) } else { CallKind::Regular };
        out.push_str(kind.start());
        match callee {
            AngularExpression::PropertyRead(receiver) => match self.resolver.resolve(callee, out) {
                Some(comments) => comments.push_to(out),
                None => self.print_property_access(receiver, out),
            },
            // As above, only what is left of dropped parentheses can need others.
            callee => {
                let operand = Operand::of(callee, self.config.changes);
                self.print_operand(callee, operand != Operand::LeftHandSide, out);
            }
        }
        kind.push_end(&args, out);
        self.span(ast.source_span)
    }

    /// The arguments of a call. Upstream translates them before the receiver, which decides the
    /// order in which variables are declared.
    fn print_apart(&mut self, args: &'t [AngularExpression<'a>], out: &mut String) -> String {
        if args.is_empty() {
            return String::new();
        }
        let start = out.len();
        self.print_all(args, out);
        out.split_off(start)
    }

    fn safe_call_kind(&self, infers_any: impl FnOnce() -> bool) -> CallKind {
        if self.config.strict_safe_navigation_types {
            if self.config.changes.has(Change::DeepSafeNavigationChains) {
                CallKind::Safe
            } else if self.config.changes.has(Change::NativeSafeCalls) {
                CallKind::WrappedSafe
            } else {
                CallKind::SafeOrUndefined
            }
        } else if infers_any() {
            CallKind::SafeWithAnyReceiver
        } else {
            CallKind::SafeWithAnyResult
        }
    }

    fn print_template_literal(&mut self, ast: &'t TemplateLiteral<'a>, out: &mut String) {
        out.push('`');
        for (index, element) in ast.elements.iter().enumerate() {
            if let Some(expression) = index.checked_sub(1).and_then(|at| ast.expressions.get(at)) {
                out.push_str("${");
                self.print(expression, out);
                out.push('}');
            }
            push_template_literal_text(out, &element.text);
        }
        out.push('`');
    }

    fn visit_arrow_function(&mut self, ast: &'t ArrowFunction<'a>, out: &mut String) -> Comments {
        let has_parentheses = ast.parameters.len() != 1;
        if has_parentheses {
            out.push('(');
        }
        for (index, parameter) in ast.parameters.iter().enumerate() {
            if index > 0 {
                out.push_str(", ");
            }
            out.push_str(&parameter.name);
            let comments = if self.config.changes.has(Change::ArrowFunctionParameterSpans) {
                self.span(parameter.source_span)
            } else {
                Comments { ignores_diagnostics: true, ..Comments::NONE }
            };
            comments.push_to(out);
        }
        out.push_str(if has_parentheses { ") => " } else { " => " });

        let mut resolver = ArrowFunctionResolver {
            outer: self.resolver,
            parameters: &ast.parameters,
            offsets: self.offsets,
        };
        let start = out.len();
        push_tcb_expr(&ast.body, out, &mut resolver, self.config, self.offsets).push_to(out);
        wrap_literal_map(out, start);
        Comments::NONE
    }

    fn is_strict_safe_navigation_chain(&self, ast: &AngularExpression<'_>) -> bool {
        if !self.config.strict_safe_navigation_types
            || !self.config.changes.has(Change::SafeNavigationChains)
        {
            return false;
        }
        let is_deep = self.config.changes.has(Change::DeepSafeNavigationChains);
        let mut current = ast;
        loop {
            current = match current {
                AngularExpression::SafePropertyRead(_)
                | AngularExpression::SafeKeyedRead(_)
                | AngularExpression::SafeCall(_) => return true,
                AngularExpression::PropertyRead(ast) if is_deep => &ast.receiver,
                AngularExpression::KeyedRead(ast) if is_deep => &ast.receiver,
                AngularExpression::Call(ast) if is_deep => &ast.receiver,
                AngularExpression::NonNullAssert(ast) if is_deep => &ast.expression,
                _ => return false,
            };
        }
    }
}

/// How a call is written (`convertToSafeCall`).
#[derive(Clone, Copy)]
enum CallKind {
    /// `a()`.
    Regular,
    /// `a?.()`.
    Safe,
    /// `(a?.())`.
    WrappedSafe,
    /// `(0 as any ? a!() : undefined)`.
    SafeOrUndefined,
    /// `(a as any)()`.
    SafeWithAnyReceiver,
    /// `(a!() as any)`.
    SafeWithAnyResult,
}

impl CallKind {
    /// The text before the receiver.
    fn start(self) -> &'static str {
        match self {
            Self::Regular | Self::Safe => "",
            Self::SafeOrUndefined => "(0 as any ? ",
            Self::WrappedSafe | Self::SafeWithAnyReceiver | Self::SafeWithAnyResult => "(",
        }
    }

    /// Appends the text after the receiver.
    fn push_end(self, args: &str, out: &mut String) {
        out.push_str(match self {
            Self::Regular => "(",
            Self::Safe | Self::WrappedSafe => "?.(",
            Self::SafeWithAnyReceiver => " as any)(",
            Self::SafeOrUndefined | Self::SafeWithAnyResult => "!(",
        });
        out.push_str(args);
        out.push_str(match self {
            Self::Regular | Self::Safe | Self::SafeWithAnyReceiver => ")",
            Self::WrappedSafe => "))",
            Self::SafeOrUndefined => ") : undefined)",
            Self::SafeWithAnyResult => ") as any)",
        });
    }
}

/// Resolves the parameters of an arrow function in its body.
struct ArrowFunctionResolver<'r, 't, 'a> {
    outer: &'r mut dyn ExpressionResolver<'t, 'a>,
    parameters: &'t [ArrowFunctionParameter<'a>],
    offsets: &'r OffsetMap,
}

impl<'t, 'a> ExpressionResolver<'t, 'a> for ArrowFunctionResolver<'_, 't, 'a> {
    fn resolve(&mut self, ast: &'t AngularExpression<'a>, out: &mut String) -> Option<Comments> {
        if let AngularExpression::PropertyRead(read) = ast
            && matches!(read.receiver, AngularExpression::ImplicitReceiver(_))
            && self.parameters.iter().any(|parameter| parameter.name == read.name)
        {
            out.push_str(&read.name);
            return Some(Comments::of_span(self.offsets.absolute_span(read.source_span)));
        }
        self.outer.resolve(ast, out)
    }

    fn wrapped(&mut self, comments: Comments) {
        self.outer.wrapped(comments);
    }
}

/// Appends a part of a template literal to `out` (`escapeTemplateLiteral`).
fn push_template_literal_text(out: &mut String, text: &str) {
    let mut rest = text;
    while let Some(at) = rest.find(['\\', '`', '$']) {
        let (before, special) = rest.split_at(at);
        out.push_str(before);
        let (escaped, len) = match special.as_bytes() {
            [b'\\', ..] => ("\\\\", 1),
            [b'`', ..] => ("\\`", 1),
            [b'$', b'{', ..] => ("$\\{", 2),
            _ => ("$", 1),
        };
        out.push_str(escaped);
        rest = &special[len..];
    }
    out.push_str(rest);
}

/// Whether View Engine infers `any` for a safe access on `receiver`
/// (`VeSafeLhsInferenceBugDetector`).
fn ve_will_infer_any_for(receiver: &AngularExpression<'_>) -> bool {
    match receiver {
        AngularExpression::Unary(ast) => ve_will_infer_any_for(&ast.expr),
        AngularExpression::Binary(ast) => {
            ve_will_infer_any_for(&ast.left) || ve_will_infer_any_for(&ast.right)
        }
        AngularExpression::Conditional(ast) => {
            ve_will_infer_any_for(&ast.condition)
                || ve_will_infer_any_for(&ast.true_exp)
                || ve_will_infer_any_for(&ast.false_exp)
        }
        AngularExpression::Interpolation(ast) => ast.expressions.iter().any(ve_will_infer_any_for),
        AngularExpression::PrefixNot(ast) => ve_will_infer_any_for(&ast.expression),
        AngularExpression::TypeofExpression(ast) => ve_will_infer_any_for(&ast.expression),
        AngularExpression::VoidExpression(ast) => ve_will_infer_any_for(&ast.expression),
        AngularExpression::NonNullAssert(ast) => ve_will_infer_any_for(&ast.expression),
        AngularExpression::ParenthesizedExpression(ast) => ve_will_infer_any_for(&ast.expression),
        AngularExpression::SpreadElement(ast) => ve_will_infer_any_for(&ast.expression),
        AngularExpression::Call(_)
        | AngularExpression::LiteralArray(_)
        | AngularExpression::LiteralMap(_)
        | AngularExpression::BindingPipe(_) => true,
        AngularExpression::Empty(_)
        | AngularExpression::Chain(_)
        | AngularExpression::SafeCall(_)
        | AngularExpression::ImplicitReceiver(_)
        | AngularExpression::ThisReceiver(_)
        | AngularExpression::KeyedRead(_)
        | AngularExpression::LiteralPrimitive(_)
        | AngularExpression::PropertyRead(_)
        | AngularExpression::SafePropertyRead(_)
        | AngularExpression::SafeKeyedRead(_)
        | AngularExpression::TemplateLiteral(_)
        | AngularExpression::TaggedTemplateLiteral(_)
        | AngularExpression::RegularExpressionLiteral(_)
        | AngularExpression::ArrowFunction(_) => false,
    }
}
