//! Ensures that track functions in `@for` loops are invoked.

use oxc_angular_binder::changes::Change;
use oxc_angular_compiler::ast::expression::AngularExpression;

use crate::extended::api::{TemplateContext, VisitedNode};
use crate::probe::Question;

pub fn visit_node(ctx: &mut TemplateContext<'_, '_, '_>, node: VisitedNode<'_, '_>) {
    let VisitedNode::ForLoopBlock(node) = node else { return };
    // If the expression is not a property read, skip it.
    let Some(track_by) = node.track_by.as_ref().map(|track_by| &track_by.ast).filter(|ast| {
        matches!(ast, AngularExpression::PropertyRead(_) | AngularExpression::SafePropertyRead(_))
    }) else {
        return;
    };
    if let Some(symbol) = ctx.template.expression_symbol(track_by) {
        let text = ctx.template.text_of(track_by.source_span());
        let message = format!(
            "The track function in the @for block should be invoked: {text}(/* arguments */)"
        );
        let span = ctx.template.offsets.span(node.source_span);
        let question = if ctx.changes.has(Change::CallableTrackObjects) {
            Question::IsCallableWithParametersOrMethod
        } else {
            Question::IsCallable
        };
        ctx.report_if((symbol, question), (span, None), &message);
    }
}
