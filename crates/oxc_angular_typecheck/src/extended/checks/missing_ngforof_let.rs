//! Ensures a user doesn't forget to omit `let` when using ngfor.
//! Will return diagnostic information when `let` is missing.

use oxc_angular_compiler::ast::r3::R3TemplateAttr;

use crate::extended::api::{TemplateContext, VisitedNode};

pub fn visit_node(ctx: &mut TemplateContext<'_, '_, '_>, node: VisitedNode<'_, '_>) {
    let VisitedNode::Template(node) = node else { return };
    let span = node.template_attrs.iter().find_map(|attr| match attr {
        R3TemplateAttr::Bound(attr) => (attr.name == "ngFor").then_some(attr.source_span),
        R3TemplateAttr::Text(attr) => (attr.name == "ngFor").then_some(attr.source_span),
    });
    if let Some(span) = span
        && node.variables.is_empty()
    {
        ctx.report(
            ctx.template.offsets.moved_span(span),
            "Your ngFor is missing a value. Did you forget to add the `let` keyword?",
        );
    }
}
