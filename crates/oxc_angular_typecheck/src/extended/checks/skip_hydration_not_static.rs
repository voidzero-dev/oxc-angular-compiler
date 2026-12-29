//! Ensures that the special attribute `ngSkipHydration` is not a binding and has no other
//! value than `"true"` or an empty value.

use oxc_angular_binder::changes::Change;

use crate::extended::api::{TemplateContext, VisitedNode};

const NG_SKIP_HYDRATION_ATTR_NAME: &str = "ngSkipHydration";

pub fn visit_node(ctx: &mut TemplateContext<'_, '_, '_>, node: VisitedNode<'_, '_>) {
    match node {
        // Binding should always error.
        VisitedNode::BoundAttribute(attribute)
            if attribute.node.name == NG_SKIP_HYDRATION_ATTR_NAME =>
        {
            let end = if ctx.changes.has(Change::ExtendedDiagnosticLinks) { "" } else { "." };
            ctx.report(
                ctx.template.attribute_span(attribute, attribute.node.source_span),
                &format!("ngSkipHydration should not be used as a binding{end}"),
            );
        }
        // No value, empty string or `"true"` are the only valid values.
        VisitedNode::TextAttribute(attribute)
            if attribute.node.name == NG_SKIP_HYDRATION_ATTR_NAME
                && !matches!(attribute.node.value.as_str(), "true" | "") =>
        {
            ctx.report(
                ctx.template.attribute_span(attribute, attribute.node.source_span),
                concat!(
                    "ngSkipHydration only accepts \"true\" or \"\" as value or no value at all. ",
                    "For example 'ngSkipHydration=\"true\"' or 'ngSkipHydration'"
                ),
            );
        }
        _ => {}
    }
}
