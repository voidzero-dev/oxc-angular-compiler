//! Ensures that there are no structural directives (something like `*select` or `*featureFlag`)
//! used in a template of a *standalone* component without importing the directive. Returns
//! diagnostics for the cases when such directives are not imported.

use oxc_angular_binder::changes::Change;
use oxc_angular_binder::t2_api::DirectiveOwner;

use super::missing_control_flow_directive::{directives_of_symbol, name_and_span};
use crate::extended::api::{TemplateContext, VisitedNode};

/// The set of known control flow directives, that `missing_control_flow_directive` covers.
const KNOWN_CONTROL_FLOW_DIRECTIVES: [&str; 8] = [
    "ngIf",
    "ngFor",
    "ngForOf",
    "ngForTrackBy",
    "ngSwitchCase",
    "ngSwitchDefault",
    "ngIfThen",
    "ngIfElse",
];

pub fn visit_node(ctx: &mut TemplateContext<'_, '_, '_>, node: VisitedNode<'_, '_>) {
    let VisitedNode::Template(node) = node else { return };
    // Avoid running this check for non-standalone components.
    if !ctx.template.is_standalone {
        return;
    }
    let is_fixed = ctx.changes.has(Change::MissingStructuralDirectiveByName);
    let known = &KNOWN_CONTROL_FLOW_DIRECTIVES[..if is_fixed { 8 } else { 6 }];
    let mut attrs = node.template_attrs.iter().map(name_and_span);
    let Some((name, span)) = attrs.find(|(name, _)| !known.contains(name)) else {
        return;
    };
    // Check if there's a directive that matches the structural directive we're checking.
    // The structural directive *foo desugars to [foo], so we need to check if any
    // directive's selector would match the attribute [foo].
    let bound = ctx.template.bound;
    let attribute = format!("[{name}]");
    let of_symbol;
    let directives = if ctx.changes.has(Change::DirectivesOfTemplates) {
        bound.get_directives_of_node(DirectiveOwner::Template(node)).unwrap_or_default()
    } else {
        of_symbol = directives_of_symbol(ctx.template, node);
        &of_symbol
    };
    let is_match =
        |&id| !is_fixed || bound.directive(id).selector.is_some_and(|it| it.contains(&attribute));
    if directives.iter().any(is_match) {
        return;
    }
    ctx.report(ctx.template.offsets.moved_span(span), &format!(
        "A structural directive `{name}` was used in the template \
         without a corresponding import in the component. \
         Make sure that the directive is included in the `@Component.imports` array of this component."
    ));
}
