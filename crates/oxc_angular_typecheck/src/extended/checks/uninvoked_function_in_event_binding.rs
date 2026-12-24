//! Ensures that function in event bindings are called. For example, `<button (click)="myFunc">
//! </button>` will not call `myFunc` when the button is clicked. Instead, it should be
//! `<button (click)="myFunc()"></button>`. This is likely not the intent of the developer.
//! Instead, the intent is likely to call `myFunc`.

use oxc_angular_binder::changes::Change;
use oxc_angular_compiler::ast::expression::{AngularExpression, ParsedEventType};
use oxc_angular_compiler::ast::r3::R3BoundEvent;

use crate::extended::api::{TemplateContext, VisitedNode};
use crate::probe::Question;

pub fn visit_node<'a>(ctx: &mut TemplateContext<'_, '_, 'a>, node: VisitedNode<'_, 'a>) {
    // If the node is not a bound event, skip it.
    let VisitedNode::BoundEvent(node) = node else { return };
    // If the node is not a regular or animation event, skip it.
    if !matches!(node.event_type, ParsedEventType::Regular | ParsedEventType::LegacyAnimation) {
        return;
    }
    let handler = ctx.parsed(&node.handler);
    let mut check = |expression: &AngularExpression<'a>| {
        let expression = ctx.parsed(expression);
        let is_checked = match expression {
            AngularExpression::ArrowFunction(_) => true,
            _ => !ctx.changes.has(Change::NoFunctionInEventBinding),
        };
        if is_checked {
            assert_expression_invoked(ctx, expression, node);
        }
    };
    match handler {
        // (click)="increment; decrement"
        AngularExpression::Chain(chain) => {
            for expression in &chain.expressions {
                check(expression);
            }
        }
        // (click)="true ? increment : decrement"
        AngularExpression::Conditional(conditional) => {
            check(&conditional.true_exp);
            check(&conditional.false_exp);
        }
        // (click)="increment"
        expression => check(expression),
    }
}

/// Asserts that the expression is invoked. If the expression is a property read, and it has a call
/// signature, a diagnostic is generated.
fn assert_expression_invoked<'a>(
    ctx: &mut TemplateContext<'_, '_, 'a>,
    expression: &AngularExpression<'a>,
    node: &R3BoundEvent<'a>,
) {
    let span = ctx.template.offsets.span(node.source_span);
    match expression {
        AngularExpression::ArrowFunction(_) => ctx.report_plain(
            span,
            concat!(
                "Arrow function will not be invoked in this event listener. ",
                "Did you intend to call a method?"
            )
            .to_string(),
        ),
        AngularExpression::PropertyRead(_) | AngularExpression::SafePropertyRead(_) => {
            if let Some(symbol) = ctx.template.expression_symbol(expression) {
                let text = ctx.template.text_of(expression.source_span());
                let message = format!("Function in event binding should be invoked: {text}()");
                ctx.report_if((symbol, Question::IsCallable), (span, None), &message);
            }
        }
        _ => {}
    }
}
