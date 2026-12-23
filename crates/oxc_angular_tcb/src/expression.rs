//! Ported from `@angular/compiler`, `src/typecheck/expression.ts`.
//!
//! Upstream makes a `TcbExpr` for each node and prints it into that of its parent, which copies
//! the text of a node once per level. Here all nodes append to one buffer. A node returns its own
//! comments and does not write them, because its parent can put them in parentheses first.

use oxc_angular_binder::offsets::OffsetMap;
use oxc_angular_compiler::AngularExpression;
use oxc_angular_compiler::ast::expression::{
    AbsoluteSourceSpan, ArrowFunction, ArrowFunctionParameter, BinaryOperator, Call, LiteralMap,
    LiteralMapKey, LiteralValue, PropertyRead, SafeKeyedRead, SafePropertyRead, TemplateLiteral,
};
use oxc_angular_compiler::output::emitter::format_number_like_js;

use crate::api::TypeCheckingConfig;
use crate::ops::codegen::{Comments, TcbExpr, push_quoted, push_span};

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
    /// variable, and [`wrapForTypeChecker`](TcbExpr::wrap_for_type_checker) changes that object.
    /// From then on the variable is written with the parentheses and the span of this use:
    /// `(_t1 /*3,7*/)`.
    fn wrapped(&mut self, comments: Comments);
}

/// Convert an expression to a `TcbExpr` directly, without going through an intermediate
/// `Expression` AST.
///
/// `resolver` is asked first for each node. `offsets` are those of the template or of the host
/// element, whichever has the expression.
pub fn ast_to_tcb_expr<'t, 'a>(
    ast: &'t AngularExpression<'a>,
    resolver: &mut dyn ExpressionResolver<'t, 'a>,
    config: &TypeCheckingConfig,
    offsets: &OffsetMap,
) -> TcbExpr {
    let mut source = String::with_capacity(64);
    let comments = push_tcb_expr(ast, &mut source, resolver, config, offsets);
    TcbExpr::with_comments(source, comments)
}

/// Appends the text of an expression to `out`, and returns its comments.
pub(crate) fn push_tcb_expr<'t, 'a>(
    ast: &'t AngularExpression<'a>,
    out: &mut String,
    resolver: &mut dyn ExpressionResolver<'t, 'a>,
    config: &TypeCheckingConfig,
    offsets: &OffsetMap,
) -> Comments {
    TcbExprTranslator { resolver, config, offsets }.translate(ast, out)
}

struct TcbExprTranslator<'r, 't, 'a> {
    resolver: &'r mut dyn ExpressionResolver<'t, 'a>,
    config: &'r TypeCheckingConfig,
    offsets: &'r OffsetMap,
}

impl<'t, 'a> TcbExprTranslator<'_, 't, 'a> {
    fn translate(&mut self, ast: &'t AngularExpression<'a>, out: &mut String) -> Comments {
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

    fn visit(&mut self, ast: &'t AngularExpression<'a>, out: &mut String) -> Comments {
        match ast {
            AngularExpression::Unary(ast) => {
                // Note that we don't need to guard against sequences like `+ +a` collapsing into
                // `++a`, because the parentheses always go around nested unary expressions.
                out.push('(');
                if ast.is_prefix {
                    out.push_str(ast.operator.as_str());
                }
                self.print(&ast.expr, out);
                if !ast.is_prefix {
                    out.push_str(ast.operator.as_str());
                }
                out.push(')');
                self.span(ast.source_span)
            }
            AngularExpression::Binary(ast) => {
                let is_wrapped = matches!(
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
                self.span(ast.source_span)
            }
            AngularExpression::VoidExpression(ast) => {
                out.push_str("void ");
                self.print_wrapped(&ast.expression, out);
                self.span(ast.source_span)
            }
            AngularExpression::PropertyRead(ast) => {
                let is_safe_chain = self.is_strict_safe_navigation_chain(&ast.receiver);
                if !is_safe_chain {
                    out.push('(');
                }
                self.print_property_access(ast, out);
                if !is_safe_chain {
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
        out.push_str("({ ");
        for (index, (key, value)) in ast.keys.iter().zip(&ast.values).enumerate() {
            if index > 0 {
                out.push_str(", ");
            }
            match key {
                LiteralMapKey::Property(key) => {
                    push_quoted(out, &key.key);
                    push_span(out, self.offsets.absolute_span(key.source_span));
                    out.push_str(": ");
                }
                LiteralMapKey::Spread(_) => out.push_str("..."),
            }
            self.print(value, out);
        }
        out.push_str(" }");
        if !self.config.strict_literal_types {
            out.push_str(" as any");
        }
        push_span(out, self.offsets.absolute_span(ast.source_span));
        out.push(')');
        Comments::NONE
    }

    fn visit_safe_property_read(
        &mut self,
        ast: &'t SafePropertyRead<'a>,
        out: &mut String,
    ) -> Comments {
        let (start, access, end) = if self.config.strict_safe_navigation_types {
            ("", "?.", "")
        } else if ve_will_infer_any_for(&ast.receiver) {
            ("(", " as any).", "")
        } else {
            ("(", "!.", " as any)")
        };
        out.push_str(start);
        self.print_wrapped(&ast.receiver, out);
        out.push_str(access);
        out.push_str(&ast.name);
        push_span(out, self.offsets.absolute_span(ast.name_span));
        out.push_str(end);
        self.span(ast.source_span)
    }

    fn visit_safe_keyed_read(&mut self, ast: &'t SafeKeyedRead<'a>, out: &mut String) -> Comments {
        let is_strict = self.config.strict_safe_navigation_types;
        let infers_any = !is_strict && ve_will_infer_any_for(&ast.receiver);
        if !is_strict {
            out.push('(');
        }
        self.print_wrapped(&ast.receiver, out);
        out.push_str(if is_strict {
            "?.["
        } else if infers_any {
            " as any)["
        } else {
            "!["
        });
        self.print(&ast.key, out);
        out.push(']');
        let comments = self.span(ast.source_span);
        if !is_strict && !infers_any {
            comments.push_to(out);
            out.push_str(" as any)");
        }
        comments
    }

    fn visit_call(&mut self, ast: &'t Call<'a>, out: &mut String) -> Comments {
        let args = self.print_apart(&ast.args, out);

        // `ve_will_infer_any_for` is true for each `Call`.
        let is_safe = matches!(
            ast.receiver,
            AngularExpression::SafePropertyRead(_) | AngularExpression::SafeKeyedRead(_)
        );
        let kind = if is_safe { self.safe_call_kind(|| true) } else { CallKind::Regular };
        out.push_str(kind.start());
        match &ast.receiver {
            AngularExpression::PropertyRead(receiver) => {
                match self.resolver.resolve(&ast.receiver, out) {
                    Some(comments) => comments.push_to(out),
                    None => self.print_property_access(receiver, out),
                }
            }
            receiver => self.print(receiver, out),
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
            CallKind::Safe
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
            Comments { ignores_diagnostics: true, ..Comments::NONE }.push_to(out);
        }
        out.push_str(if has_parentheses { ") => " } else { " => " });

        let mut resolver = ArrowFunctionResolver {
            outer: self.resolver,
            parameters: &ast.parameters,
            offsets: self.offsets,
        };
        push_tcb_expr(&ast.body, out, &mut resolver, self.config, self.offsets).push_to(out);
        Comments::NONE
    }

    fn is_strict_safe_navigation_chain(&self, ast: &AngularExpression<'_>) -> bool {
        if !self.config.strict_safe_navigation_types {
            return false;
        }
        let mut current = ast;
        loop {
            current = match current {
                AngularExpression::SafePropertyRead(_)
                | AngularExpression::SafeKeyedRead(_)
                | AngularExpression::SafeCall(_) => return true,
                AngularExpression::PropertyRead(ast) => &ast.receiver,
                AngularExpression::KeyedRead(ast) => &ast.receiver,
                AngularExpression::Call(ast) => &ast.receiver,
                AngularExpression::NonNullAssert(ast) => &ast.expression,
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
            Self::SafeWithAnyReceiver | Self::SafeWithAnyResult => "(",
        }
    }

    /// Appends the text after the receiver.
    fn push_end(self, args: &str, out: &mut String) {
        out.push_str(match self {
            Self::Regular => "(",
            Self::Safe => "?.(",
            Self::SafeWithAnyReceiver => " as any)(",
            Self::SafeWithAnyResult => "!(",
        });
        out.push_str(args);
        out.push_str(if matches!(self, Self::SafeWithAnyResult) { ") as any)" } else { ")" });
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
