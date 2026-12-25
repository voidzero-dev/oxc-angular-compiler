//! Ensures the left side of a nullish coalescing operation is nullable.
//! Returns diagnostics for the cases where the operator is useless.
//! This check should only be used if `strictNullChecks` is enabled,
//! otherwise it would produce inaccurate results.

use oxc_angular_binder::changes::Change;
use oxc_angular_compiler::ast::expression::{AngularExpression, BinaryOperator};

use crate::extended::api::{
    TemplateContext, VisitedNode, as_binary, is_access_from_unchecked_index,
};
use crate::probe::Question;

pub fn visit_node(
    ctx: &mut TemplateContext<'_, '_, '_>,
    node: VisitedNode<'_, '_>,
    no_unchecked_indexed_access: bool,
) {
    let VisitedNode::Expression(expression) = node else { return };
    let Some(binary) = as_binary(expression) else { return };
    let is_unchecked = ctx.changes.has(Change::NullishChecksFollowIndexedAccess)
        && !no_unchecked_indexed_access
        && is_access_from_unchecked_index(&binary.left);
    if binary.operation == BinaryOperator::NullishCoalescing && !is_unchecked {
        check(
            ctx,
            expression,
            &binary.left,
            concat!(
                "The left side of this nullish coalescing operation does not include 'null' or ",
                "'undefined' in its type, therefore the '??' operator can be safely removed."
            ),
        );
    }
}

/// Reports `message` for `node` if `left` can be neither `null` nor `undefined`.
pub(super) fn check(
    ctx: &mut TemplateContext<'_, '_, '_>,
    node: &AngularExpression<'_>,
    left: &AngularExpression<'_>,
    message: &str,
) {
    let left = ctx.parsed(left);
    // When `noUncheckedIndexedAccess` is disabled, an indexed access is not checked
    // and may result in `undefined`.
    let symbols = (ctx.template.expression_symbol(left), ctx.template.expression_symbol(node));
    if let (Some(left), Some(symbol)) = symbols {
        let span = ctx.template.offsets.absolute_span(node.source_span());
        ctx.report_if((left, Question::IsNeverNullish), (span, Some(symbol)), message);
    }
}
