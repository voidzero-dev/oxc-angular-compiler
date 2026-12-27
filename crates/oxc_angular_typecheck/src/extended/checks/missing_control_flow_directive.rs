//! Ensures that there are no known control flow directives (such as `*ngIf` and `*ngFor`)
//! used in a template of a *standalone* component without importing a corresponding directive
//! or the `CommonModule`. Returns diagnostics for the cases when such directives are not imported.
//!
//! Note: this check only handles the cases when structural directive syntax is used (e.g. `*ngIf`).
//! Regular binding syntax (e.g. `[ngIf]`) is handled separately in type checker and treated as a
//! hard error instead of a warning.

use oxc_angular_binder::changes::Change;
use oxc_angular_binder::t2_api::{BindingConsumer, BindingNode, DirectiveOwner, ReferenceTarget};
use oxc_angular_binder::t2_binder::R3BoundTarget;
use oxc_angular_compiler::ast::r3::{R3Node, R3Template, R3TemplateAttr};
use oxc_span::Span;

use crate::extended::api::{TemplateContext, VisitedNode};
use crate::probe::{Question, SymbolQuery};

/// The name of an attribute of a `*directive`, and the span of its key or of all of it.
pub(super) fn name_and_span<'t>(attr: &'t R3TemplateAttr<'_>) -> (&'t str, Span) {
    match attr {
        R3TemplateAttr::Bound(attr) => (attr.name.as_str(), attr.key_span),
        R3TemplateAttr::Text(attr) => {
            (attr.name.as_str(), attr.key_span.unwrap_or(attr.source_span))
        }
    }
}

/// The set of known control flow directives and their counterpart names, with the built-in
/// control flow that replaces them (`KNOWN_CONTROL_FLOW_DIRECTIVES`).
fn known_control_flow_directive(name: &str) -> Option<(&'static str, &'static str)> {
    Some(match name {
        "ngIf" => ("NgIf", "@if"),
        "ngFor" => ("NgFor", "@for"),
        "ngSwitchCase" => ("NgSwitchCase", "@switch with @case"),
        "ngSwitchDefault" => ("NgSwitchDefault", "@switch with @default"),
        _ => return None,
    })
}

/// Whether the element with the `*` has a directive that a variable of the type-check block is for.
/// The type checker finds that one by its span, which is also that of the template.
fn has_directive_on_element(bound: &R3BoundTarget<'_, '_>, template: &R3Template<'_>) -> bool {
    let Some(R3Node::Element(element)) = template.children.first() else { return false };
    if element.source_span != template.source_span {
        return false;
    }
    let inputs = element.inputs.iter().map(BindingNode::BoundAttribute);
    let attributes = element.attributes.iter().map(BindingNode::TextAttribute);
    let outputs = element.outputs.iter().map(BindingNode::BoundEvent);
    inputs.chain(attributes).chain(outputs).any(|binding| {
        matches!(bound.get_consumer_of_binding(binding), Some(BindingConsumer::Directive(_)))
    }) || element.references.iter().any(|reference| {
        matches!(bound.get_reference_target(reference), Some(ReferenceTarget::Directive { .. }))
    })
}

pub fn visit_node(ctx: &mut TemplateContext<'_, '_, '_>, node: VisitedNode<'_, '_>) {
    let VisitedNode::Template(node) = node else { return };
    // Avoid running this check for non-standalone components.
    if !ctx.template.is_standalone {
        return;
    }
    let found = node.template_attrs.iter().find_map(|attr| {
        let (name, span) = name_and_span(attr);
        Some((name, span, known_control_flow_directive(name)?))
    });
    let Some((name, span, (directive, built_in))) = found else { return };
    let directives = ctx.template.bound.get_directives_of_node(DirectiveOwner::Template(node));
    // If there are any directives matched on this node, the directive was imported: either as such
    // or another one with the same selector.
    if directives.is_some_and(|directives| !directives.is_empty()) {
        return;
    }
    let span = ctx.template.offsets.moved_span(span);
    let message = format!(
        "The `*{name}` directive was used in the template, \
         but neither the `{directive}` directive nor the `CommonModule` was imported. \
         Use Angular's built-in control flow {built_in} or \
         make sure that either the `{directive}` directive or the `CommonModule` \
         is included in the `@Component.imports` array of this component."
    );
    if ctx.changes.has(Change::DirectivesOfTemplates) {
        ctx.report(span, &message);
    } else if !has_directive_on_element(ctx.template.bound, node) {
        // The symbol of the template was asked for its directives.
        ctx.report_if((SymbolQuery::Template, Question::Exists), (span, None), &message);
    }
}
