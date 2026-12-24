//! A check which detects when the `.px`, `.%`, and `.em` suffixes are used with an attribute
//! binding. These suffixes are only available for style bindings.

use oxc_angular_binder::changes::Change;
use oxc_angular_compiler::ast::expression::BindingType;

use crate::extended::api::{TemplateContext, VisitedNode};

pub fn visit_node(ctx: &mut TemplateContext<'_, '_, '_>, node: VisitedNode<'_, '_>) {
    let VisitedNode::BoundAttribute(attribute) = node else { return };
    let node = attribute.node;
    if node.binding_type == BindingType::Attribute
        && [".px", ".%", ".em"].iter().any(|suffix| node.name.ends_with(suffix))
    {
        ctx.report(
            ctx.template.attribute_span(attribute, node.key_span),
            if ctx.changes.has(Change::ExtendedDiagnosticLinks) {
                "The '.px', '.%', '.em' suffixes are only supported on style bindings"
            } else {
                "The '.px', '.%', '.em' suffixes are only supported on style bindings."
            },
        );
    }
}
