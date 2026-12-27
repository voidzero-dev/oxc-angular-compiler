//! OXC Expression to OutputExpression converter.
//!
//! This module converts OXC AST expressions (from the TypeScript/JavaScript parser)
//! to Angular's OutputExpression for use in component definitions.
//!
//! This is needed because Angular decorator properties like `animations`, `providers`,
//! and `viewProviders` can contain complex expressions that need to be preserved
//! in the compiled output.
//!
//! Reference: The TypeScript Angular compiler uses `WrappedNodeExpr<ts.Expression>`
//! to wrap the original AST node. Since we cannot pass OXC AST nodes through our
//! output pipeline, we convert them directly to OutputExpression.

use oxc_allocator::{Allocator, Box, Vec as OxcVec};
use oxc_ast::ast::{
    Argument, ArrayExpressionElement, BindingPattern, Expression, ObjectPropertyKind, PropertyKey,
    UnaryOperator as OxcUnaryOperator,
};
use oxc_span::{GetSpan, Span};
use oxc_str::{Ident, JSStr};

use super::ast::{
    ArrowFunctionBody, ArrowFunctionExpr, BinaryOperator, BinaryOperatorExpr, CommaExpr,
    ConditionalExpr, FnParam, InstantiateExpr, InvokeFunctionExpr, LiteralArrayExpr, LiteralExpr,
    LiteralMapEntry, LiteralMapExpr, LiteralValue, NotExpr, OutputExpression, OutputStatement,
    ParenthesizedExpr, RawSourceExpr, ReadKeyExpr, ReadPropExpr, ReadVarExpr, ReturnStatement,
    SpreadElementExpr, TemplateLiteralElement, TemplateLiteralExpr, TypeofExpr, UnaryOperator,
    UnaryOperatorExpr, VoidExpr,
};
use super::source_map::file_span;
use crate::directive::quote_string_literal;

// ============================================================================
// Main Conversion Function
// ============================================================================

/// A string literal from the source as an output expression.
///
/// ngtsc copies such a literal as written (a `WrappedNodeExpr`), and the
/// TypeScript printer keeps its source text, while it escapes text outside
/// ASCII in a literal the compiler creates. So a literal with text outside ASCII
/// keeps its source text here; any other becomes a plain string literal.
pub fn string_literal_expr<'a>(
    allocator: &'a Allocator,
    lit: &oxc_ast::ast::StringLiteral<'a>,
) -> OutputExpression<'a> {
    if let Some(source) = string_literal_as_written(lit) {
        return raw_source(allocator, source);
    }
    match lit.value.as_str() {
        Some(value) => OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::String(value.into()), source_span: None },
            &allocator,
        )),
        // A lone surrogate (`'\uD800'`) has no `&str`; with no source text,
        // print its exact UTF-16 escapes.
        None => OutputExpression::RawSource(Box::new_in(
            RawSourceExpr {
                source: Ident::from(allocator.alloc_str(&quote_string_literal(lit))),
                is_copy: false,
                source_span: None,
            },
            &allocator,
        )),
    }
}

/// Source text printed as is.
pub fn raw_source<'a>(allocator: &'a Allocator, source: Ident<'a>) -> OutputExpression<'a> {
    OutputExpression::RawSource(Box::new_in(
        RawSourceExpr { source, is_copy: false, source_span: None },
        &allocator,
    ))
}

/// The source text, quotes included, of a string literal that holds text
/// outside ASCII (or a lone surrogate, which has no `&str`), for output that
/// keeps it as written like ngtsc does (see [`string_literal_expr`]).
pub fn string_literal_as_written<'a>(lit: &oxc_ast::ast::StringLiteral<'a>) -> Option<Ident<'a>> {
    let raw = lit.raw?;
    lit.value.as_str().is_none_or(|value| !value.is_ascii()).then(|| raw.into())
}

/// [`string_literal_as_written`] for a string literal or a template literal
/// with no expressions (`` `é` ``).
pub fn literal_as_written<'a>(
    allocator: &'a Allocator,
    expr: &Expression<'a>,
) -> Option<Ident<'a>> {
    match expr {
        Expression::StringLiteral(lit) => string_literal_as_written(lit),
        Expression::TemplateLiteral(tpl) if tpl.expressions.is_empty() => {
            let quasi = tpl.quasis.first()?;
            let cooked = quasi.value.cooked?;
            cooked.as_str().is_none_or(|value| !value.is_ascii()).then(|| {
                Ident::from(allocator.alloc_str(&format!("`{}`", quasi.value.raw.as_str())))
            })
        }
        _ => None,
    }
}

/// The receiver of a member access (see [`number_operand`]).
fn member_receiver<'a>(
    allocator: &'a Allocator,
    object: &Expression<'a>,
    source_text: Option<&'a str>,
) -> Option<OutputExpression<'a>> {
    let receiver = convert_oxc_expression(allocator, object, source_text)?;
    Some(number_operand(allocator, receiver, true))
}

/// `operand` in parentheses when it is a number literal that would not
/// parse as one there: a negative number (`(-1).toFixed()`, `(-1)()`,
/// `new (-1)()`, `(-1) ** 2`), and, as the receiver of a member access
/// (`member`), an integer (`(5).toFixed()`, not `5.toFixed()`). A negative
/// number here can only be an inlined `const enum` read (a negative literal
/// in the source is a unary `-`); an integer receiver is mostly one too
/// (the source's `(5)` stays a parenthesized expression), and the source's
/// `5..toFixed()` prints `(5).toFixed()`.
fn number_operand<'a>(
    allocator: &'a Allocator,
    operand: OutputExpression<'a>,
    member: bool,
) -> OutputExpression<'a> {
    let wrap = matches!(&operand, OutputExpression::Literal(lit)
        if matches!(lit.value, LiteralValue::Number(n) if n < 0.0
            || (member
                && crate::output::emitter::format_number_like_js(n)
                    .bytes()
                    .all(|b| b.is_ascii_digit()))));
    if !wrap {
        return operand;
    }
    OutputExpression::Parenthesized(Box::new_in(
        ParenthesizedExpr { expr: Box::new_in(operand, &allocator), source_span: None },
        &allocator,
    ))
}

/// Convert an OXC Expression to an OutputExpression.
///
/// This handles common expression types used in Angular decorator properties.
/// Returns `None` if the expression type is not supported.
///
/// # Arguments
/// * `allocator` - The allocator for creating new nodes
/// * `expr` - The OXC expression to convert
/// * `source_text` - Optional source text for falling back to raw source when
///   complex expressions (e.g., block-body arrow functions with unsupported
///   statement types) cannot be fully represented in the output AST.
///
/// # Returns
/// `Some(OutputExpression)` if conversion succeeded, `None` otherwise.
pub fn convert_oxc_expression<'a>(
    allocator: &'a Allocator,
    expr: &Expression<'a>,
    source_text: Option<&'a str>,
) -> Option<OutputExpression<'a>> {
    let mut converted = convert_expression_kind(allocator, expr, source_text)?;
    converted.set_missing_source_span(file_span(expr.span()));
    Some(converted)
}

/// [`convert_oxc_expression`] without the span of `expr` itself.
fn convert_expression_kind<'a>(
    allocator: &'a Allocator,
    expr: &Expression<'a>,
    source_text: Option<&'a str>,
) -> Option<OutputExpression<'a>> {
    match expr {
        // Literals
        Expression::BooleanLiteral(lit) => Some(OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Boolean(lit.value.into()), source_span: None },
            &allocator,
        ))),

        Expression::NullLiteral(_) => Some(OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Null, source_span: None },
            &allocator,
        ))),

        Expression::NumericLiteral(lit) => Some(OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Number(lit.value.into()), source_span: None },
            &allocator,
        ))),

        Expression::StringLiteral(lit) => Some(string_literal_expr(allocator, lit)),

        // Identifiers
        Expression::Identifier(id) => {
            Some(crate::util::identifier_value(allocator, id, source_text))
        }

        // Array expressions
        Expression::ArrayExpression(arr) => convert_array_expression(allocator, arr, source_text),

        // Object expressions
        Expression::ObjectExpression(obj) => convert_object_expression(allocator, obj, source_text),

        // Call expressions
        Expression::CallExpression(call) => convert_call_expression(allocator, call, source_text),

        // New expressions
        Expression::NewExpression(new_expr) => {
            convert_new_expression(allocator, new_expr, source_text)
        }

        // Arrow function expressions
        Expression::ArrowFunctionExpression(arrow) => {
            convert_arrow_function_expression(allocator, arrow, source_text)
        }

        // Function expressions - fall back to raw source if available
        Expression::FunctionExpression(func) => make_raw_source(allocator, source_text, func.span),

        // Class expressions - fall back to raw source if available
        // (ngtsc emits them as written, e.g. a `@ViewChild(class Foo {})` predicate)
        Expression::ClassExpression(class) => make_raw_source(allocator, source_text, class.span),

        // A read of another file's ambient `const enum`, inlined like
        // TypeScript does (see `ambient_enum_reads`).
        Expression::StaticMemberExpression(_) | Expression::ComputedMemberExpression(_)
            if let Some(value) = source_text.and_then(|source| {
                crate::component::signal_debug_name::inlined_const_enum(
                    source,
                    oxc_span::GetSpan::span(expr),
                )
            }) =>
        {
            Some(OutputExpression::Literal(Box::new_in(
                LiteralExpr {
                    value: match value {
                        oxc_syntax::constant_value::ConstantValue::Number(n) => {
                            LiteralValue::Number(n.into())
                        }
                        oxc_syntax::constant_value::ConstantValue::String(s) => {
                            LiteralValue::String(Ident::from(allocator.alloc_str(s.as_str())))
                        }
                    },
                    source_span: None,
                },
                &allocator,
            )))
        }

        // Member expressions
        Expression::StaticMemberExpression(member) => {
            let receiver = member_receiver(allocator, &member.object, source_text)?;
            Some(OutputExpression::ReadProp(Box::new_in(
                ReadPropExpr {
                    receiver: Box::new_in(receiver, &allocator),
                    name: member.property.name.clone().into(),
                    optional: member.optional,
                    source_span: None,
                },
                &allocator,
            )))
        }

        Expression::ComputedMemberExpression(member) => {
            let receiver = member_receiver(allocator, &member.object, source_text)?;
            let index = convert_oxc_expression(allocator, &member.expression, source_text)?;
            Some(OutputExpression::ReadKey(Box::new_in(
                ReadKeyExpr {
                    receiver: Box::new_in(receiver, &allocator),
                    index: Box::new_in(index, &allocator),
                    optional: member.optional,
                    source_span: None,
                },
                &allocator,
            )))
        }

        // Chain expression (optional chaining)
        Expression::ChainExpression(chain) => {
            convert_chain_element(allocator, &chain.expression, source_text)
        }

        // Binary expressions
        Expression::BinaryExpression(bin) => {
            let mut lhs = convert_oxc_expression(allocator, &bin.left, source_text)?;
            if bin.operator == oxc_ast::ast::BinaryOperator::Exponential {
                lhs = number_operand(allocator, lhs, false);
            }
            let rhs = convert_oxc_expression(allocator, &bin.right, source_text)?;
            let operator = convert_oxc_binary_operator(bin.operator)?;
            Some(OutputExpression::BinaryOperator(Box::new_in(
                BinaryOperatorExpr {
                    operator,
                    lhs: Box::new_in(lhs, &allocator),
                    rhs: Box::new_in(rhs, &allocator),
                    source_span: None,
                },
                &allocator,
            )))
        }

        // Logical expressions (&&, ||, ??)
        Expression::LogicalExpression(logical) => {
            let lhs = convert_oxc_expression(allocator, &logical.left, source_text)?;
            let rhs = convert_oxc_expression(allocator, &logical.right, source_text)?;
            let operator = match logical.operator {
                oxc_ast::ast::LogicalOperator::And => BinaryOperator::And,
                oxc_ast::ast::LogicalOperator::Or => BinaryOperator::Or,
                oxc_ast::ast::LogicalOperator::Coalesce => BinaryOperator::NullishCoalesce,
            };
            Some(OutputExpression::BinaryOperator(Box::new_in(
                BinaryOperatorExpr {
                    operator,
                    lhs: Box::new_in(lhs, &allocator),
                    rhs: Box::new_in(rhs, &allocator),
                    source_span: None,
                },
                &allocator,
            )))
        }

        // Unary expressions
        Expression::UnaryExpression(unary) => {
            convert_unary_expression(allocator, unary, source_text)
        }

        // Conditional expressions (ternary)
        Expression::ConditionalExpression(cond) => {
            let condition = convert_oxc_expression(allocator, &cond.test, source_text)?;
            let true_case = convert_oxc_expression(allocator, &cond.consequent, source_text)?;
            let false_case = convert_oxc_expression(allocator, &cond.alternate, source_text)?;
            Some(OutputExpression::Conditional(Box::new_in(
                ConditionalExpr {
                    condition: Box::new_in(condition, &allocator),
                    true_case: Box::new_in(true_case, &allocator),
                    false_case: Some(Box::new_in(false_case, &allocator)),
                    source_span: None,
                },
                &allocator,
            )))
        }

        // Template literals
        Expression::TemplateLiteral(tpl) => convert_template_literal(allocator, tpl, source_text),

        // Parenthesized expressions
        Expression::ParenthesizedExpression(paren) => {
            let inner = convert_oxc_expression(allocator, &paren.expression, source_text)?;
            Some(OutputExpression::Parenthesized(Box::new_in(
                ParenthesizedExpr { expr: Box::new_in(inner, &allocator), source_span: None },
                &allocator,
            )))
        }

        // Sequence expressions (comma operator)
        Expression::SequenceExpression(seq) => {
            let mut parts = OxcVec::with_capacity_in(seq.expressions.len(), &allocator);
            for expr in &seq.expressions {
                parts.push(convert_oxc_expression(allocator, expr, source_text)?);
            }
            Some(OutputExpression::Comma(Box::new_in(
                CommaExpr { parts, source_span: None },
                &allocator,
            )))
        }

        // This expression
        Expression::ThisExpression(_) => Some(OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("this"), source_span: None },
            &allocator,
        ))),

        // TypeScript type expressions - unwrap the inner expression
        // These don't affect runtime behavior, just compile-time type checking
        Expression::TSAsExpression(ts_as) => {
            convert_oxc_expression(allocator, &ts_as.expression, source_text)
        }
        Expression::TSTypeAssertion(ts_assert) => {
            convert_oxc_expression(allocator, &ts_assert.expression, source_text)
        }
        Expression::TSSatisfiesExpression(ts_satisfies) => {
            convert_oxc_expression(allocator, &ts_satisfies.expression, source_text)
        }
        Expression::TSNonNullExpression(ts_non_null) => {
            convert_oxc_expression(allocator, &ts_non_null.expression, source_text)
        }
        Expression::TSInstantiationExpression(ts_inst) => {
            convert_oxc_expression(allocator, &ts_inst.expression, source_text)
        }

        // Anything else (a regular expression, a bigint, `import.meta`, a tagged
        // template, `import()`, an assignment, ...) keeps its source text, as
        // ngtsc's `WrappedNodeExpr` prints the source node.
        _ => make_raw_source(allocator, source_text, expr.span()),
    }
}

// ============================================================================
// Helper Functions
// ============================================================================

/// Convert an OXC array expression to an OutputExpression.
fn convert_array_expression<'a>(
    allocator: &'a Allocator,
    arr: &oxc_ast::ast::ArrayExpression<'a>,
    source_text: Option<&'a str>,
) -> Option<OutputExpression<'a>> {
    let mut entries = OxcVec::with_capacity_in(arr.elements.len(), &allocator);

    for element in &arr.elements {
        match element {
            ArrayExpressionElement::SpreadElement(spread) => {
                // Convert the inner expression and wrap it in SpreadElement
                let inner_expr = convert_oxc_expression(allocator, &spread.argument, source_text)?;
                let spread_expr = OutputExpression::SpreadElement(Box::new_in(
                    SpreadElementExpr {
                        expr: Box::new_in(inner_expr, &allocator),
                        source_span: Some(file_span(spread.span)),
                    },
                    &allocator,
                ));
                entries.push(spread_expr);
            }
            ArrayExpressionElement::Elision(_) => {
                // Elision (empty slot) - push undefined
                entries.push(OutputExpression::Literal(Box::new_in(
                    LiteralExpr { value: LiteralValue::Undefined, source_span: None },
                    &allocator,
                )));
            }
            _ => {
                // Regular expression element
                let expr_ref = element.to_expression();
                let converted = convert_oxc_expression(allocator, expr_ref, source_text)?;
                entries.push(converted);
            }
        }
    }

    Some(OutputExpression::LiteralArray(Box::new_in(
        LiteralArrayExpr { entries, source_span: None },
        &allocator,
    )))
}

/// Convert an OXC object expression to an OutputExpression.
fn convert_object_expression<'a>(
    allocator: &'a Allocator,
    obj: &oxc_ast::ast::ObjectExpression<'a>,
    source_text: Option<&'a str>,
) -> Option<OutputExpression<'a>> {
    // A `LiteralMap` entry is a plain `key: value` pair, so methods (`a() {}`),
    // accessors (`get a() {}`), computed keys (`[a]: 1`) and other key kinds
    // cannot be represented, nor can a key with a lone surrogate (`'\uD800'`).
    // Keep such objects as written rather than emitting an altered object.
    if obj.properties.iter().any(|prop| {
        matches!(prop, ObjectPropertyKind::MethodProperty(_))
            || matches!(prop, ObjectPropertyKind::ObjectProperty(p) if !is_plain_property(p)
            || matches!(&p.key, PropertyKey::StaticStringLiteral(lit) | PropertyKey::StringLiteral(lit) if lit.value.has_lone_surrogate()))
    }) {
        return make_raw_source(allocator, source_text, obj.span);
    }
    convert_plain_properties(allocator, obj, source_text)
}

/// The comments of `gap`, the text between two properties of an object, or between one and a brace,
/// as [`LiteralMapEntry::comments`] has those before a key. TypeScript prints them all, except
/// those on the line of the opening brace when the first property is on another line.
fn comments_in<'a>(
    allocator: &'a Allocator,
    source_text: Option<&'a str>,
    gap: Span,
    is_first: bool,
) -> Option<(Ident<'a>, Ident<'a>)> {
    let gap = source_text?.get(gap.start as usize..gap.end as usize)?;
    let mut rest = &gap[gap.find('/')?..];
    if is_first && gap.contains('\n') && !gap[..gap.len() - rest.len()].contains('\n') {
        // Up to the first line break outside a comment.
        while let Some(comment) = leading_comment(rest) {
            rest = &rest[comment.len()..];
            let blank = rest.find('/').unwrap_or(rest.len());
            if rest[..blank].contains('\n') {
                rest = &rest[blank..];
                break;
            }
            rest = &rest[blank..];
        }
    }
    let mut comments = std::string::String::new();
    while let Some(comment) = leading_comment(rest) {
        comments.push_str(comment.trim_end());
        comments.push(if comment.starts_with("//") { '\n' } else { ' ' });
        rest = &rest[comment.len()..];
        rest = &rest[rest.find('/').unwrap_or(rest.len())..];
    }
    (!comments.is_empty()).then(|| (Ident::from(allocator.alloc_str(&comments)), Ident::from("")))
}

/// The comment `text` starts with, without the end of its line.
fn leading_comment(text: &str) -> Option<&str> {
    let end = if text.starts_with("//") {
        text.find(['\n', '\r', '\u{2028}', '\u{2029}']).unwrap_or(text.len())
    } else {
        text.strip_prefix("/*")?.find("*/")? + 4
    };
    Some(&text[..end])
}

/// Whether a property is a `key: value` pair with an identifier, string or number key.
pub fn is_plain_property(p: &oxc_ast::ast::ObjectProperty<'_>) -> bool {
    !p.key.is_computed()
        && matches!(
            p.key,
            PropertyKey::StaticIdentifier(_)
                | PropertyKey::StaticStringLiteral(_)
                | PropertyKey::StringLiteral(_)
                | PropertyKey::StaticNumericLiteral(_)
                | PropertyKey::NumericLiteral(_)
        )
}

/// Convert an object expression, keeping only its plain `key: value` pairs and
/// spreads. ngtsc rebuilds a component's metadata the same way when it inlines
/// resources (`transformDecoratorResources`).
pub fn convert_plain_properties<'a>(
    allocator: &'a Allocator,
    obj: &oxc_ast::ast::ObjectExpression<'a>,
    source_text: Option<&'a str>,
) -> Option<OutputExpression<'a>> {
    let mut entries = OxcVec::with_capacity_in(obj.properties.len(), &allocator);
    // Where the comments before the next property start.
    let mut start = obj.span.start + 1;

    for (index, prop) in obj.properties.iter().enumerate() {
        let gap = Span::new(start, prop.span().start);
        start = prop.span().end;
        match prop {
            ObjectPropertyKind::ObjectProperty(p) => {
                if !is_plain_property(p) {
                    continue;
                }
                // A quoted key with text outside ASCII keeps its source text,
                // as ngtsc copies the object as written.
                if let PropertyKey::StaticStringLiteral(lit) | PropertyKey::StringLiteral(lit) =
                    &p.key
                    && let Some(key) = string_literal_as_written(lit)
                    && lit.value.as_str().is_some()
                {
                    let value = convert_oxc_expression(allocator, &p.value, source_text)?;
                    entries.push(LiteralMapEntry {
                        comments: comments_in(allocator, source_text, gap, index == 0),
                        key_span: Some(file_span(p.key.span())),
                        ..LiteralMapEntry::with_key_as_written(key, value)
                    });
                    continue;
                }
                let (key, quoted) = match &p.key {
                    PropertyKey::StaticIdentifier(id) => (id.name.clone().into(), false),
                    // A key with a lone surrogate (`'\uD800'`) has no `&str`
                    // form and the emitter re-quotes keys, so leave it out.
                    PropertyKey::StaticStringLiteral(lit) | PropertyKey::StringLiteral(lit) => {
                        match lit.value.as_str() {
                            Some(key) => (Ident::from(key), true),
                            None => continue,
                        }
                    }
                    PropertyKey::StaticNumericLiteral(lit) | PropertyKey::NumericLiteral(lit) => {
                        (Ident::from(allocator.alloc_str(&lit.value.to_string())), true)
                    }
                    _ => continue,
                };

                // Convert the value
                let value = convert_oxc_expression(allocator, &p.value, source_text)?;

                entries.push(LiteralMapEntry {
                    shorthand: p.shorthand,
                    comments: comments_in(allocator, source_text, gap, index == 0),
                    key_span: Some(file_span(p.key.span())),
                    ..LiteralMapEntry::new(key, value, quoted)
                });
            }
            // Not a plain property, so left out like the ones above.
            ObjectPropertyKind::MethodProperty(_) => continue,
            ObjectPropertyKind::SpreadProperty(spread) => {
                let value = convert_oxc_expression(allocator, &spread.argument, source_text)?;
                entries.push(LiteralMapEntry {
                    comments: comments_in(allocator, source_text, gap, index == 0),
                    key_span: Some(file_span(spread.span)),
                    ..LiteralMapEntry::spread(value)
                });
            }
        }
    }
    if let Some(last) = entries.last_mut()
        && let Some((after, _)) =
            comments_in(allocator, source_text, Span::new(start, obj.span.end - 1), false)
    {
        last.comments = Some((last.comments.map_or(Ident::from(""), |(before, _)| before), after));
    }

    Some(OutputExpression::LiteralMap(Box::new_in(
        LiteralMapExpr { entries, source_span: None },
        &allocator,
    )))
}

/// Convert an OXC call expression to an OutputExpression.
fn convert_call_expression<'a>(
    allocator: &'a Allocator,
    call: &oxc_ast::ast::CallExpression<'a>,
    source_text: Option<&'a str>,
) -> Option<OutputExpression<'a>> {
    convert_call_expression_with_optional(allocator, call, call.optional, source_text)
}

/// Convert an OXC call expression to an OutputExpression with explicit optional flag.
fn convert_call_expression_with_optional<'a>(
    allocator: &'a Allocator,
    call: &oxc_ast::ast::CallExpression<'a>,
    optional: bool,
    source_text: Option<&'a str>,
) -> Option<OutputExpression<'a>> {
    // Convert the callee
    let fn_expr = convert_oxc_expression(allocator, &call.callee, source_text)?;
    let fn_expr = number_operand(allocator, fn_expr, false);

    // Convert arguments
    let mut args = OxcVec::with_capacity_in(call.arguments.len(), &allocator);
    for arg in &call.arguments {
        match arg {
            Argument::SpreadElement(spread) => {
                // Keep the spread — `f(...P)` is not `f(P)` (issue #511).
                let expr = convert_oxc_expression(allocator, &spread.argument, source_text)?;
                args.push(OutputExpression::SpreadElement(Box::new_in(
                    SpreadElementExpr {
                        expr: Box::new_in(expr, &allocator),
                        source_span: Some(file_span(spread.span)),
                    },
                    &allocator,
                )));
            }
            _ => {
                let expr = arg.to_expression();
                let converted = convert_oxc_expression(allocator, expr, source_text)?;
                args.push(converted);
            }
        }
    }

    Some(OutputExpression::InvokeFunction(Box::new_in(
        InvokeFunctionExpr {
            fn_expr: Box::new_in(fn_expr, &allocator),
            args,
            pure: false,
            optional,
            source_span: None,
        },
        &allocator,
    )))
}

/// Convert an OXC new expression to an OutputExpression.
fn convert_new_expression<'a>(
    allocator: &'a Allocator,
    new_expr: &oxc_ast::ast::NewExpression<'a>,
    source_text: Option<&'a str>,
) -> Option<OutputExpression<'a>> {
    // Convert the callee (class expression)
    let class_expr = convert_oxc_expression(allocator, &new_expr.callee, source_text)?;
    let class_expr = number_operand(allocator, class_expr, false);

    // Convert arguments
    let mut args = OxcVec::with_capacity_in(new_expr.arguments.len(), &allocator);
    for arg in &new_expr.arguments {
        match arg {
            Argument::SpreadElement(spread) => {
                // Keep the spread — `new X(...P)` is not `new X(P)` (#511).
                let expr = convert_oxc_expression(allocator, &spread.argument, source_text)?;
                args.push(OutputExpression::SpreadElement(Box::new_in(
                    SpreadElementExpr {
                        expr: Box::new_in(expr, &allocator),
                        source_span: Some(file_span(spread.span)),
                    },
                    &allocator,
                )));
            }
            _ => {
                let expr = arg.to_expression();
                let converted = convert_oxc_expression(allocator, expr, source_text)?;
                args.push(converted);
            }
        }
    }

    Some(OutputExpression::Instantiate(Box::new_in(
        InstantiateExpr {
            class_expr: Box::new_in(class_expr, &allocator),
            args,
            source_span: None,
        },
        &allocator,
    )))
}

/// Convert an OXC arrow function expression to an OutputExpression.
fn convert_arrow_function_expression<'a>(
    allocator: &'a Allocator,
    arrow: &oxc_ast::ast::ArrowFunctionExpression<'a>,
    source_text: Option<&'a str>,
) -> Option<OutputExpression<'a>> {
    // `ArrowFunctionExpr`/`FnParam` can't express `async`, default values,
    // or a rest parameter — emit the source verbatim (types stripped), as
    // for destructured params and non-arrow function expressions. Dropping
    // any of these would change runtime behavior (issue #512).
    if arrow.r#async
        || arrow.params.rest.is_some()
        || arrow.params.items.iter().any(|p| p.initializer.is_some())
    {
        return make_raw_source(allocator, source_text, arrow.span);
    }

    // Convert parameters
    let mut params = OxcVec::with_capacity_in(arrow.params.items.len(), &allocator);
    for param in &arrow.params.items {
        // For simplicity, only handle identifier patterns
        if let BindingPattern::BindingIdentifier(id) = &param.pattern {
            params.push(FnParam { name: id.name.clone().into() });
        } else {
            // Complex patterns not supported — fall back to raw source if available
            return make_raw_source(allocator, source_text, arrow.span);
        }
    }

    // Convert body
    let body = if let Some(expr) = arrow.get_expression() {
        // Expression body: () => expr
        match convert_oxc_expression(allocator, expr, source_text) {
            Some(converted) => ArrowFunctionBody::Expression(Box::new_in(converted, &allocator)),
            None => {
                // Unsupported expression (e.g., await, yield, class) —
                // fall back to raw source for the entire arrow
                return make_raw_source(allocator, source_text, arrow.span);
            }
        }
    } else if let Some(fn_body) = arrow.get_function_body() {
        // Block body: () => { ... }
        // If any statement cannot be converted, fall back to raw source to avoid
        // silently dropping statements (which corrupts the function body).
        let mut statements = OxcVec::with_capacity_in(fn_body.statements.len(), &allocator);
        for stmt in &fn_body.statements {
            match convert_statement(allocator, stmt, source_text) {
                Some(output_stmt) => statements.push(output_stmt),
                None => {
                    // Unsupported statement type — fall back to raw source
                    return make_raw_source(allocator, source_text, arrow.span);
                }
            }
        }
        ArrowFunctionBody::Statements(statements)
    } else {
        return None;
    };

    Some(OutputExpression::ArrowFunction(Box::new_in(
        ArrowFunctionExpr { params, body, source_span: None },
        &allocator,
    )))
}

/// Convert an OXC statement to an OutputStatement (limited support).
///
/// Returns `None` for unsupported statement types (e.g., variable declarations,
/// if/else, for loops, try/catch, etc.). The caller should fall back to raw
/// source preservation when this returns `None`.
fn convert_statement<'a>(
    allocator: &'a Allocator,
    stmt: &oxc_ast::ast::Statement<'a>,
    source_text: Option<&'a str>,
) -> Option<OutputStatement<'a>> {
    match stmt {
        oxc_ast::ast::Statement::ReturnStatement(ret) => {
            // ReturnStatement.value is required, so a bare `return` gives undefined
            let value = match &ret.argument {
                Some(expr) => convert_oxc_expression(allocator, expr, source_text)?,
                None => OutputExpression::Literal(Box::new_in(
                    LiteralExpr { value: LiteralValue::Undefined, source_span: None },
                    &allocator,
                )),
            };
            Some(OutputStatement::Return(Box::new_in(
                ReturnStatement { value, source_span: None },
                &allocator,
            )))
        }
        oxc_ast::ast::Statement::ExpressionStatement(expr_stmt) => {
            let expr = convert_oxc_expression(allocator, &expr_stmt.expression, source_text)?;
            Some(OutputStatement::Expression(Box::new_in(
                super::ast::ExpressionStatement { expr, source_span: None },
                &allocator,
            )))
        }
        // Other statement types not supported — caller should fall back to raw source
        _ => None,
    }
}

/// Convert an OXC unary expression to an OutputExpression.
fn convert_unary_expression<'a>(
    allocator: &'a Allocator,
    unary: &oxc_ast::ast::UnaryExpression<'a>,
    source_text: Option<&'a str>,
) -> Option<OutputExpression<'a>> {
    let expr = convert_oxc_expression(allocator, &unary.argument, source_text)?;

    match unary.operator {
        OxcUnaryOperator::LogicalNot => Some(OutputExpression::Not(Box::new_in(
            NotExpr { condition: Box::new_in(expr, &allocator), source_span: None },
            &allocator,
        ))),
        OxcUnaryOperator::Typeof => Some(OutputExpression::Typeof(Box::new_in(
            TypeofExpr { expr: Box::new_in(expr, &allocator), source_span: None },
            &allocator,
        ))),
        OxcUnaryOperator::Void => Some(OutputExpression::Void(Box::new_in(
            VoidExpr { expr: Box::new_in(expr, &allocator), source_span: None },
            &allocator,
        ))),
        OxcUnaryOperator::UnaryPlus => Some(OutputExpression::UnaryOperator(Box::new_in(
            UnaryOperatorExpr {
                operator: UnaryOperator::Plus,
                expr: Box::new_in(expr, &allocator),
                parens: false,
                source_span: None,
                is_prefix: true,
            },
            &allocator,
        ))),
        OxcUnaryOperator::UnaryNegation => Some(OutputExpression::UnaryOperator(Box::new_in(
            UnaryOperatorExpr {
                operator: UnaryOperator::Minus,
                expr: Box::new_in(expr, &allocator),
                parens: false,
                source_span: None,
                is_prefix: true,
            },
            &allocator,
        ))),
        // Not in the output AST
        OxcUnaryOperator::BitwiseNot | OxcUnaryOperator::Delete => {
            make_raw_source(allocator, source_text, unary.span)
        }
    }
}

/// Convert an OXC template literal to an OutputExpression.
fn convert_template_literal<'a>(
    allocator: &'a Allocator,
    tpl: &oxc_ast::ast::TemplateLiteral<'a>,
    source_text: Option<&'a str>,
) -> Option<OutputExpression<'a>> {
    // Convert quasis to template literal elements
    let mut elements = OxcVec::with_capacity_in(tpl.quasis.len(), &allocator);
    for quasi in &tpl.quasis {
        // A cooked value with a lone surrogate (`\uD800`) has no `&str`: use
        // `raw`, as for an invalid escape. The emitter prints `raw_text` anyway.
        let text = quasi.value.cooked.and_then(JSStr::as_arena_str).unwrap_or(quasi.value.raw);
        let raw_text = quasi.value.raw.clone();

        elements.push(TemplateLiteralElement {
            text: text.into(),
            raw_text: raw_text.into(),
            source_span: None,
        });
    }

    // Convert expressions
    let mut expressions = OxcVec::with_capacity_in(tpl.expressions.len(), &allocator);
    for expr in &tpl.expressions {
        expressions.push(convert_oxc_expression(allocator, expr, source_text)?);
    }

    Some(OutputExpression::TemplateLiteral(Box::new_in(
        TemplateLiteralExpr { elements, expressions, source_span: None },
        &allocator,
    )))
}

/// Convert an OXC ChainElement to an OutputExpression.
///
/// ChainElement is used in optional chaining expressions (`a?.b`, `a?.[b]`, `a?.()`)
/// and can be a CallExpression, MemberExpression, or TSNonNullExpression.
fn convert_chain_element<'a>(
    allocator: &'a Allocator,
    element: &oxc_ast::ast::ChainElement<'a>,
    source_text: Option<&'a str>,
) -> Option<OutputExpression<'a>> {
    use oxc_ast::ast::ChainElement;

    match element {
        ChainElement::CallExpression(call) => {
            // For call expressions within a chain, the optional flag is already set on the call
            convert_call_expression_with_optional(allocator, call, call.optional, source_text)
        }
        ChainElement::TSNonNullExpression(ts_non_null) => {
            // TypeScript non-null assertion (!) - just convert the inner expression
            convert_oxc_expression(allocator, &ts_non_null.expression, source_text)
        }
        ChainElement::ComputedMemberExpression(member) => {
            let receiver = member_receiver(allocator, &member.object, source_text)?;
            let index = convert_oxc_expression(allocator, &member.expression, source_text)?;
            Some(OutputExpression::ReadKey(Box::new_in(
                ReadKeyExpr {
                    receiver: Box::new_in(receiver, &allocator),
                    index: Box::new_in(index, &allocator),
                    optional: member.optional,
                    source_span: None,
                },
                &allocator,
            )))
        }
        ChainElement::StaticMemberExpression(member) => {
            let receiver = member_receiver(allocator, &member.object, source_text)?;
            Some(OutputExpression::ReadProp(Box::new_in(
                ReadPropExpr {
                    receiver: Box::new_in(receiver, &allocator),
                    name: member.property.name.clone().into(),
                    optional: member.optional,
                    source_span: None,
                },
                &allocator,
            )))
        }
        ChainElement::PrivateFieldExpression(_) => {
            // Private fields (#field) are not supported
            None
        }
    }
}

/// Convert an OXC binary operator to an OutputExpression binary operator.
fn convert_oxc_binary_operator(op: oxc_ast::ast::BinaryOperator) -> Option<BinaryOperator> {
    use oxc_ast::ast::BinaryOperator as OxcBinOp;
    match op {
        OxcBinOp::Equality => Some(BinaryOperator::Equals),
        OxcBinOp::Inequality => Some(BinaryOperator::NotEquals),
        OxcBinOp::StrictEquality => Some(BinaryOperator::Identical),
        OxcBinOp::StrictInequality => Some(BinaryOperator::NotIdentical),
        OxcBinOp::LessThan => Some(BinaryOperator::Lower),
        OxcBinOp::LessEqualThan => Some(BinaryOperator::LowerEquals),
        OxcBinOp::GreaterThan => Some(BinaryOperator::Bigger),
        OxcBinOp::GreaterEqualThan => Some(BinaryOperator::BiggerEquals),
        OxcBinOp::Addition => Some(BinaryOperator::Plus),
        OxcBinOp::Subtraction => Some(BinaryOperator::Minus),
        OxcBinOp::Multiplication => Some(BinaryOperator::Multiply),
        OxcBinOp::Division => Some(BinaryOperator::Divide),
        OxcBinOp::Remainder => Some(BinaryOperator::Modulo),
        OxcBinOp::Exponential => Some(BinaryOperator::Exponentiation),
        OxcBinOp::BitwiseAnd => Some(BinaryOperator::BitwiseAnd),
        OxcBinOp::BitwiseOR => Some(BinaryOperator::BitwiseOr),
        OxcBinOp::BitwiseXOR => Some(BinaryOperator::BitwiseXor),
        OxcBinOp::ShiftLeft => Some(BinaryOperator::LeftShift),
        OxcBinOp::ShiftRight => Some(BinaryOperator::RightShift),
        OxcBinOp::ShiftRightZeroFill => Some(BinaryOperator::UnsignedRightShift),
        OxcBinOp::In => Some(BinaryOperator::In),
        OxcBinOp::Instanceof => Some(BinaryOperator::Instanceof),
    }
}

/// Create a `RawSource` expression from source text and span.
///
/// The source text is the original TypeScript source, so this function
/// strips TypeScript type annotations by parsing, transforming, and
/// re-generating the expression as JavaScript. Signal calls inside it get
/// their `debugName` like the file's own text (ngtsc prints the same node).
///
/// Returns `None` if `source_text` is not available.
pub(crate) fn make_raw_source<'a>(
    allocator: &'a Allocator,
    source_text: Option<&'a str>,
    span: Span,
) -> Option<OutputExpression<'a>> {
    let source = source_text?;
    let raw = crate::component::signal_debug_name::source_text(source, span);
    let js = strip_expression_types(&raw);
    Some(OutputExpression::RawSource(Box::new_in(
        RawSourceExpr {
            source: Ident::from(allocator.alloc_str(&js)),
            is_copy: js == source[span.start as usize..span.end as usize],
            source_span: Some(file_span(span)),
        },
        &allocator,
    )))
}

/// Strip TypeScript type annotations from an expression source string.
///
/// Fast path: tries parsing as ESM JavaScript first. If the expression is
/// already valid JS (no type annotations), returns it as-is without running
/// the heavier semantic/transform/codegen pipeline.
///
/// Slow path: if JS parsing fails (likely due to TS syntax), wraps the
/// expression, parses as TypeScript module, strips types via transformer,
/// and codegens to JavaScript.
fn strip_expression_types(expr_source: &str) -> String {
    use std::path::Path;

    // Fast path: try parsing as JS module. If it succeeds, the expression
    // is already valid JavaScript — return as-is without transformation.
    {
        let allocator = oxc_allocator::Allocator::default();
        let wrapped = format!("0,({expr_source})");
        let source_type = oxc_span::SourceType::mjs();
        let parser_ret = oxc_parser::Parser::new(&allocator, &wrapped, source_type).parse();
        if !parser_ret.fatal_error && parser_ret.diagnostics.is_empty() {
            return expr_source.to_string();
        }
    }

    // Slow path: expression contains TypeScript syntax — run full pipeline.
    let allocator = oxc_allocator::Allocator::default();
    let wrapped = format!("0,({expr_source})");
    // Use module TypeScript so import.meta and ESM syntax are valid.
    let source_type = oxc_span::SourceType::ts().with_module(true);
    let parser_ret = oxc_parser::Parser::new(&allocator, &wrapped, source_type).parse();

    if parser_ret.fatal_error {
        return expr_source.to_string();
    }

    let mut program = parser_ret.program;
    // The transformer's enum lowering reads the member values that
    // `with_enum_eval` computes; without them it panics on any `enum`.
    let semantic_ret = oxc_semantic::SemanticBuilder::new()
        .with_excess_capacity(2.0)
        .with_enum_eval(true)
        .build(&program);

    let transform_options = oxc_transformer::TransformOptions {
        typescript: oxc_transformer::TypeScriptOptions {
            remove_class_fields_without_initializer: true,
            ..Default::default()
        },
        assumptions: oxc_transformer::CompilerAssumptions {
            set_public_class_fields: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let transformer =
        oxc_transformer::Transformer::new(&allocator, Path::new("_.mts"), &transform_options);
    transformer.build_with_scoping(semantic_ret.semantic.into_scoping(), &mut program);

    let codegen_ret =
        crate::util::print_program::print_program(&allocator, &mut program, &wrapped, None, true);

    // Strip the wrapper: codegen produces "0, (expr);\n" → extract "expr"
    let code = codegen_ret.code.trim_end();
    if let Some(rest) = code.strip_prefix("0, (").or_else(|| code.strip_prefix("0,(")) {
        if let Some(inner) = rest.strip_suffix(");") {
            return inner.to_string();
        }
    }
    // Codegen drops parentheses it doesn't need, e.g. "0, { a() {} };"
    if let Some(inner) = code.strip_prefix("0, ").and_then(|rest| rest.strip_suffix(';')) {
        return inner.to_string();
    }

    // Fallback: return original
    expr_source.to_string()
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use oxc_allocator::Allocator;
    use oxc_parser::Parser;
    use oxc_span::SourceType;

    fn parse_expression<'a>(allocator: &'a Allocator, source: &'a str) -> Expression<'a> {
        let source_type = SourceType::mjs();
        let parser = Parser::new(allocator, source, source_type);
        parser.parse_expression().unwrap_or_else(|_| panic!("Failed to parse expression: {source}"))
    }

    #[test]
    fn test_convert_string_literal() {
        let allocator = Allocator::default();
        let expr = parse_expression(&allocator, r#""hello""#);
        let result = convert_oxc_expression(&allocator, &expr, None);
        assert!(result.is_some());
        if let Some(OutputExpression::Literal(lit)) = result {
            assert!(matches!(lit.value, LiteralValue::String(_)));
        } else {
            panic!("Expected Literal expression");
        }
    }

    #[test]
    fn test_convert_number_literal() {
        let allocator = Allocator::default();
        let expr = parse_expression(&allocator, "42");
        let result = convert_oxc_expression(&allocator, &expr, None);
        assert!(result.is_some());
        if let Some(OutputExpression::Literal(lit)) = result {
            if let LiteralValue::Number(n) = lit.value {
                assert!((n - 42.0).abs() < f64::EPSILON);
            } else {
                panic!("Expected Number literal");
            }
        } else {
            panic!("Expected Literal expression");
        }
    }

    #[test]
    fn test_convert_identifier() {
        let allocator = Allocator::default();
        let expr = parse_expression(&allocator, "myVar");
        let result = convert_oxc_expression(&allocator, &expr, None);
        assert!(result.is_some());
        if let Some(OutputExpression::ReadVar(var)) = result {
            assert_eq!(var.name.as_str(), "myVar");
        } else {
            panic!("Expected ReadVar expression");
        }
    }

    #[test]
    fn test_convert_array_expression() {
        let allocator = Allocator::default();
        let expr = parse_expression(&allocator, "[1, 2, 3]");
        let result = convert_oxc_expression(&allocator, &expr, None);
        assert!(result.is_some());
        if let Some(OutputExpression::LiteralArray(arr)) = result {
            assert_eq!(arr.entries.len(), 3);
        } else {
            panic!("Expected LiteralArray expression");
        }
    }

    #[test]
    fn test_convert_object_expression() {
        let allocator = Allocator::default();
        let expr = parse_expression(&allocator, "{ a: 1, b: 2 }");
        let result = convert_oxc_expression(&allocator, &expr, None);
        assert!(result.is_some());
        if let Some(OutputExpression::LiteralMap(map)) = result {
            assert_eq!(map.entries.len(), 2);
        } else {
            panic!("Expected LiteralMap expression");
        }
    }

    #[test]
    fn test_convert_call_expression() {
        let allocator = Allocator::default();
        let expr = parse_expression(&allocator, "foo(1, 2)");
        let result = convert_oxc_expression(&allocator, &expr, None);
        assert!(result.is_some());
        if let Some(OutputExpression::InvokeFunction(call)) = result {
            assert_eq!(call.args.len(), 2);
        } else {
            panic!("Expected InvokeFunction expression");
        }
    }

    #[test]
    fn test_convert_member_expression() {
        let allocator = Allocator::default();
        let expr = parse_expression(&allocator, "obj.prop");
        let result = convert_oxc_expression(&allocator, &expr, None);
        assert!(result.is_some());
        if let Some(OutputExpression::ReadProp(prop)) = result {
            assert_eq!(prop.name.as_str(), "prop");
        } else {
            panic!("Expected ReadProp expression");
        }
    }

    #[test]
    fn test_convert_spread_in_array() {
        let allocator = Allocator::default();
        let expr = parse_expression(&allocator, "[...arr, 1, 2]");
        let result = convert_oxc_expression(&allocator, &expr, None);
        assert!(result.is_some());
        if let Some(OutputExpression::LiteralArray(arr)) = result {
            assert_eq!(arr.entries.len(), 3);
            // First element should be a SpreadElement
            assert!(
                matches!(arr.entries.first(), Some(OutputExpression::SpreadElement(_))),
                "Expected first element to be SpreadElement"
            );
            // Verify the spread contains the correct identifier
            if let Some(OutputExpression::SpreadElement(spread)) = arr.entries.first() {
                assert!(
                    matches!(spread.expr.as_ref(), OutputExpression::ReadVar(v) if v.name.as_str() == "arr"),
                    "Expected spread to contain 'arr' identifier"
                );
            }
        } else {
            panic!("Expected LiteralArray expression");
        }
    }

    #[test]
    fn test_convert_multiple_spreads_in_array() {
        let allocator = Allocator::default();
        let expr = parse_expression(&allocator, "[...a, ...b, c]");
        let result = convert_oxc_expression(&allocator, &expr, None);
        assert!(result.is_some());
        if let Some(OutputExpression::LiteralArray(arr)) = result {
            assert_eq!(arr.entries.len(), 3);
            // First two elements should be SpreadElements
            assert!(matches!(arr.entries.get(0), Some(OutputExpression::SpreadElement(_))));
            assert!(matches!(arr.entries.get(1), Some(OutputExpression::SpreadElement(_))));
            // Third element should be a regular identifier
            assert!(matches!(arr.entries.get(2), Some(OutputExpression::ReadVar(_))));
        } else {
            panic!("Expected LiteralArray expression");
        }
    }

    #[test]
    fn test_convert_spread_in_object() {
        // SpreadProperty in object expressions was previously skipped (// Skip for now).
        // Now that LiteralMapEntry::spread() exists, it should be preserved.
        let allocator = Allocator::default();
        let expr = parse_expression(&allocator, "{ ...base, key: 'val' }");
        let result = convert_oxc_expression(&allocator, &expr, None);
        assert!(result.is_some(), "Expected Some result");
        if let Some(OutputExpression::LiteralMap(map)) = result {
            assert_eq!(map.entries.len(), 2, "Expected 2 entries (spread + property)");
            // First entry should be a spread
            let first = &map.entries[0];
            assert!(first.is_spread, "Expected first entry to be a spread");
            // Second entry should be a regular property
            let second = &map.entries[1];
            assert!(!second.is_spread, "Expected second entry to be a regular property");
            assert_eq!(second.key.as_str(), "key");
        } else {
            panic!("Expected LiteralMap expression, got: {:?}", result);
        }
    }

    #[test]
    fn test_convert_optional_chaining_property() {
        let allocator = Allocator::default();
        let expr = parse_expression(&allocator, "obj?.prop");
        let result = convert_oxc_expression(&allocator, &expr, None);
        assert!(result.is_some());
        if let Some(OutputExpression::ReadProp(prop)) = result {
            assert_eq!(prop.name.as_str(), "prop");
            assert!(prop.optional, "Expected optional to be true for ?.");
        } else {
            panic!("Expected ReadProp expression");
        }
    }

    #[test]
    fn test_convert_optional_chaining_computed() {
        let allocator = Allocator::default();
        let expr = parse_expression(&allocator, "obj?.[key]");
        let result = convert_oxc_expression(&allocator, &expr, None);
        assert!(result.is_some());
        if let Some(OutputExpression::ReadKey(key)) = result {
            assert!(key.optional, "Expected optional to be true for ?.[");
        } else {
            panic!("Expected ReadKey expression");
        }
    }

    #[test]
    fn test_convert_optional_chaining_call() {
        let allocator = Allocator::default();
        let expr = parse_expression(&allocator, "fn?.()");
        let result = convert_oxc_expression(&allocator, &expr, None);
        assert!(result.is_some());
        if let Some(OutputExpression::InvokeFunction(call)) = result {
            assert!(call.optional, "Expected optional to be true for ?.()");
        } else {
            panic!("Expected InvokeFunction expression");
        }
    }

    #[test]
    fn test_convert_optional_chaining_chain() {
        // Test a longer optional chain like: val?.trim().toLowerCase()
        let allocator = Allocator::default();
        let expr = parse_expression(&allocator, "val?.trim().toLowerCase()");
        let result = convert_oxc_expression(&allocator, &expr, None);
        assert!(result.is_some(), "Failed to convert optional chain expression");

        // The expression structure is:
        // InvokeFunction { fn_expr: ReadProp(toLowerCase), args: [] }
        // where ReadProp.receiver is InvokeFunction { fn_expr: ReadProp(trim, optional=true), args: [] }
        // where ReadProp.receiver is ReadVar(val)
        if let Some(OutputExpression::InvokeFunction(_)) = result {
            // Successfully converted the complex optional chain
        } else {
            panic!("Expected InvokeFunction expression for val?.trim().toLowerCase()");
        }
    }

    #[test]
    fn test_convert_arrow_with_optional_chain() {
        // Test the specific case from the issue: (val: string) => val?.trim().toLowerCase()
        let allocator = Allocator::default();
        let source_type = SourceType::ts();
        let parser = Parser::new(&allocator, "(val) => val?.trim().toLowerCase()", source_type);
        let expr = parser.parse_expression().expect("Failed to parse expression");
        let result = convert_oxc_expression(&allocator, &expr, None);
        assert!(result.is_some(), "Failed to convert arrow function with optional chain");
    }

    #[test]
    fn test_block_body_arrow_with_unsupported_stmts_without_source_text() {
        // Without source_text, a block-body arrow with unsupported statements returns None
        let allocator = Allocator::default();
        let source = "() => { const x = 1; return x; }";
        let expr = parse_expression(&allocator, source);
        let result = convert_oxc_expression(&allocator, &expr, None);
        // Without source_text, conversion fails (returns None) because
        // the const declaration cannot be represented
        assert!(result.is_none(), "Should return None without source_text for unsupported stmts");
    }

    #[test]
    fn test_block_body_arrow_with_unsupported_stmts_with_source_text() {
        // With source_text, a block-body arrow with unsupported statements falls back to RawSource
        let allocator = Allocator::default();
        let source = "() => { const x = 1; return x; }";
        let expr = parse_expression(&allocator, source);
        let result = convert_oxc_expression(&allocator, &expr, Some(source));
        assert!(result.is_some(), "Should succeed with source_text");
        if let Some(OutputExpression::RawSource(raw)) = result {
            let raw_str = raw.source.as_str();
            assert!(
                raw_str.contains("const x = 1") && raw_str.contains("return x"),
                "Should preserve the arrow function body. Got: {raw_str}"
            );
        } else {
            panic!("Expected RawSource expression, got {result:?}");
        }
    }

    #[test]
    fn test_block_body_arrow_with_if_statement() {
        // The exact case from the issue: useFactory with if/const
        let allocator = Allocator::default();
        let source = "() => { const config = inject(AppConfig); if (config.useMock) { return new MockService(); } return new RealService(config); }";
        let expr = parse_expression(&allocator, source);
        let result = convert_oxc_expression(&allocator, &expr, Some(source));
        assert!(result.is_some(), "Should succeed with source_text for complex arrow");
        assert!(
            matches!(result, Some(OutputExpression::RawSource(_))),
            "Should be RawSource for arrow with if statement"
        );
    }

    #[test]
    fn test_block_body_arrow_with_only_return_still_converts() {
        // A block-body arrow with only return and expression statements should still
        // convert normally (not fall back to RawSource)
        let allocator = Allocator::default();
        let source = "() => { return 42; }";
        let expr = parse_expression(&allocator, source);
        let result = convert_oxc_expression(&allocator, &expr, Some(source));
        assert!(result.is_some());
        // Should NOT be RawSource since return statements are supported
        assert!(
            matches!(result, Some(OutputExpression::ArrowFunction(_))),
            "Should be ArrowFunction, not RawSource, for simple block body"
        );
    }

    #[test]
    fn test_function_expression_falls_back_to_raw_source() {
        // Function expressions should fall back to RawSource
        let allocator = Allocator::default();
        let source = "function() { return 42; }";
        let expr = parse_expression(&allocator, source);
        let result = convert_oxc_expression(&allocator, &expr, Some(source));
        assert!(result.is_some(), "Should succeed with source_text for function expression");
        if let Some(OutputExpression::RawSource(raw)) = result {
            let raw_str = raw.source.as_str();
            assert!(
                raw_str.contains("function()") && raw_str.contains("return 42"),
                "Should preserve function expression. Got: {raw_str}"
            );
        } else {
            panic!("Expected RawSource expression for function expression");
        }
    }

    #[test]
    fn test_function_expression_without_source_text_returns_none() {
        // Function expressions without source_text return None
        let allocator = Allocator::default();
        let source = "function() { return 42; }";
        let expr = parse_expression(&allocator, source);
        let result = convert_oxc_expression(&allocator, &expr, None);
        assert!(result.is_none(), "Should return None without source_text");
    }

    #[test]
    fn test_expression_body_arrow_unaffected_by_source_text() {
        // Expression-body arrows should still work normally
        let allocator = Allocator::default();
        let source = "() => 42";
        let expr = parse_expression(&allocator, source);
        let result = convert_oxc_expression(&allocator, &expr, Some(source));
        assert!(result.is_some());
        assert!(
            matches!(result, Some(OutputExpression::ArrowFunction(_))),
            "Expression-body arrow should still be ArrowFunction"
        );
    }

    #[test]
    fn test_raw_source_strips_typescript_types() {
        // RawSource should strip TypeScript type annotations to produce valid JS
        let allocator = Allocator::default();
        // Parse as TypeScript (not mjs) to include type annotations
        let source_type = SourceType::ts();
        let source =
            "(dep: SomeType) => { const x: MyType = dep.getValue(); return new Service(x); }";
        let parser = Parser::new(&allocator, source, source_type);
        let expr = parser.parse_expression().expect("Failed to parse expression");
        let result = convert_oxc_expression(&allocator, &expr, Some(source));
        assert!(result.is_some(), "Should succeed with source_text for typed arrow");
        if let Some(OutputExpression::RawSource(raw)) = result {
            let raw_str = raw.source.as_str();
            // Type annotations should be stripped
            assert!(
                !raw_str.contains(": SomeType") && !raw_str.contains(": MyType"),
                "TypeScript type annotations should be stripped. Got: {raw_str}"
            );
            // But the actual code should be preserved
            assert!(
                raw_str.contains("dep.getValue()") && raw_str.contains("return new Service(x)"),
                "JavaScript code should be preserved. Got: {raw_str}"
            );
        } else {
            panic!("Expected RawSource expression, got {result:?}");
        }
    }

    #[test]
    fn test_strip_expression_types_basic() {
        let result = strip_expression_types("(x: number) => x + 1");
        assert!(!result.contains(": number"), "Should strip type annotation. Got: {result}");
        assert!(result.contains("=> x + 1"), "Should preserve expression. Got: {result}");
    }

    #[test]
    fn test_strip_expression_types_keeps_tagged_templates() {
        let result = strip_expression_types("String.raw`</script>` as string");
        assert_eq!(result, "String.raw`</script>`");
    }

    #[test]
    fn test_object_with_method_falls_back_to_raw_source_without_types() {
        let allocator = Allocator::default();
        let source = "{ attach(x: string): string { return x; }, [key]: 1 }";
        let expr = Parser::new(&allocator, source, SourceType::ts())
            .parse_expression()
            .expect("Failed to parse expression");
        let result = convert_oxc_expression(&allocator, &expr, Some(source));
        let Some(OutputExpression::RawSource(raw)) = result else {
            panic!("Expected RawSource expression, got {result:?}");
        };
        let raw = raw.source.as_str();
        assert!(!raw.contains(": string"), "Should strip type annotations. Got: {raw}");
        assert!(raw.contains("attach(x)") && raw.contains("[key]: 1"), "Got: {raw}");
    }

    /// A string with a lone surrogate has no `&str`: the literal, and an
    /// object keyed by one, are kept as written.
    #[test]
    fn test_lone_surrogate_strings_are_kept_as_written() {
        let allocator = Allocator::default();
        let source = r"['\uD800', { '\uDC00': 1 }, 'ok']";
        let expr = parse_expression(&allocator, source);
        let Some(OutputExpression::LiteralArray(array)) =
            convert_oxc_expression(&allocator, &expr, Some(source))
        else {
            panic!("Expected LiteralArray expression");
        };
        let entries: std::vec::Vec<_> = array
            .entries
            .iter()
            .map(|entry| match entry {
                OutputExpression::RawSource(raw) => format!("raw {}", raw.source),
                OutputExpression::Literal(lit) => format!("literal {:?}", lit.value),
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert_eq!(entries, [r"raw '\uD800'", r"raw { '\uDC00': 1 }", r#"literal String("ok")"#]);
    }

    /// A synthesized literal (no source text) with a lone surrogate prints
    /// its exact UTF-16 escapes.
    #[test]
    fn test_lone_surrogate_string_without_raw_is_escaped() {
        let allocator = Allocator::default();
        let mut expr = parse_expression(&allocator, r"'a\uD800\u00e9'");
        let Expression::StringLiteral(lit) = &mut expr else { panic!("Expected StringLiteral") };
        lit.raw = None;
        let Some(OutputExpression::RawSource(raw)) =
            convert_oxc_expression(&allocator, &expr, None)
        else {
            panic!("Expected RawSource expression");
        };
        assert_eq!(raw.source.as_str(), r#""a\uD800\u00E9""#);
    }
}
