//! Ensures the two-way binding syntax is correct: `([name])="value"` should be `[(name)]`.

use crate::extended::api::{TemplateContext, VisitedNode};

pub fn visit_node(ctx: &mut TemplateContext<'_, '_, '_>, node: VisitedNode<'_, '_>) {
    let VisitedNode::BoundEvent(node) = node else { return };
    let name = node.name.as_str();
    let Some(inner) = name.strip_prefix('[').and_then(|name| name.strip_suffix(']')) else {
        return;
    };
    let span = ctx.template.offsets.span(node.source_span);
    let bound_syntax = ctx.template.file.slice(span.start, span.end);
    let expected = bound_syntax.replacen(&format!("({name})"), &format!("[({inner})]"), 1);
    ctx.report(span, &format!(
        "In the two-way binding syntax the parentheses should be inside the brackets, ex. '{expected}'"
    ));
}
