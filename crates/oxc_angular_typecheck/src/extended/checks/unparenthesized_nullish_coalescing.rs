//! Ensures that parentheses are used to disambiguate precedence when nullish coalescing is mixed
//! with logical and/or. Returns diagnostics for the cases where parentheses are needed.

use oxc_angular_binder::changes::Change;
use oxc_angular_compiler::ast::expression::{AngularExpression, BinaryOperator};

use crate::extended::api::{TemplateContext, VisitedNode, as_binary};
use crate::probe::Question;

pub fn visit_node(ctx: &mut TemplateContext<'_, '_, '_>, node: VisitedNode<'_, '_>) {
    let VisitedNode::Expression(expression) = node else { return };
    let Some(binary) = as_binary(expression) else { return };
    let is_nullish = |node: &AngularExpression<'_>| {
        as_binary(node).is_some_and(|node| node.operation == BinaryOperator::NullishCoalescing)
    };
    if matches!(binary.operation, BinaryOperator::And | BinaryOperator::Or)
        && (is_nullish(&binary.left) || is_nullish(&binary.right))
        && let Some(symbol) = ctx.template.expression_symbol(expression)
    {
        let span = ctx.template.offsets.absolute_span(binary.source_span);
        let end = if ctx.changes.has(Change::ExtendedDiagnosticLinks) { "" } else { "." };
        let message = format!(
            "Parentheses are required to disambiguate precedence when mixing '??' with '&&' and \
             '||'{end}"
        );
        ctx.report_if((symbol, Question::Exists), (span, Some(symbol)), &message);
    }
}
