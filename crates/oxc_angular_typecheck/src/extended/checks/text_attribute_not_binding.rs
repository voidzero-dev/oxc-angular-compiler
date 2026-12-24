//! Ensures that attributes that have the "special" angular binding prefix (attr., style., and
//! class.) are interpreted as bindings. For example, `<div attr.id="my-id"></div>` will not
//! interpret this as an `AttributeBinding` to `id` but rather just a `TmplAstTextAttribute`. This
//! is likely not the intent of the developer. Instead, the intent is likely to have the `id` be set
//! to 'my-id'.

use std::fmt::Write;

use crate::extended::api::{TemplateContext, VisitedNode};

pub fn visit_node(ctx: &mut TemplateContext<'_, '_, '_>, node: VisitedNode<'_, '_>) {
    let VisitedNode::TextAttribute(attribute) = node else { return };
    let (name, value) = (attribute.node.name.as_str(), attribute.node.value.as_str());
    let static_attr = name.strip_prefix("attr.");
    if static_attr.is_none() && !name.starts_with("style.") && !name.starts_with("class.") {
        return;
    }
    let span = ctx.template.attribute_span(attribute, attribute.node.source_span);
    if let Some(static_attr) = static_attr {
        let mut text =
            "Static attributes should be written without the 'attr.' prefix.".to_string();
        if !value.is_empty() {
            let _ = write!(text, " For example, {static_attr}=\"{value}\".");
        }
        // Upstream leaves out the code and the link here.
        ctx.report_plain(span, text);
        return;
    }
    let mut text =
        "Attribute, style, and class bindings should be enclosed with square braces.".to_string();
    if !value.is_empty() {
        // true/false are special cases because we don't want to convert them to strings but
        // rather maintain the logical true/false when bound.
        let quote = if matches!(value, "true" | "false") { "" } else { "'" };
        let _ = write!(text, " For example, '[{name}]=\"{quote}{value}{quote}\"'.");
    }
    ctx.report(span, &text);
}
