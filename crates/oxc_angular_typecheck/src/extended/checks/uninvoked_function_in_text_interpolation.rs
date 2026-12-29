//! Ensures that functions in text interpolations are called.

use oxc_angular_compiler::ast::expression::AngularExpression;

use crate::extended::api::{TemplateContext, VisitedNode};
use crate::probe::Question;

pub fn visit_node(ctx: &mut TemplateContext<'_, '_, '_>, node: VisitedNode<'_, '_>) {
    // Interpolations like `{{ myFunction }}`.
    let VisitedNode::Expression(AngularExpression::Interpolation(node)) = node else { return };
    for expression in &node.expressions {
        let name = match expression {
            AngularExpression::PropertyRead(read) => read.name,
            AngularExpression::SafePropertyRead(read) => read.name,
            // If the expression is not a property read, skip it.
            _ => continue,
        };
        if let Some(symbol) = ctx.template.expression_symbol(expression) {
            let message = format!("Function in text interpolation should be invoked: {name}()");
            let span = ctx.template.offsets.absolute_span(expression.source_span());
            ctx.report_if((symbol, Question::IsCallable), (span, Some(symbol)), &message);
        }
    }
}
