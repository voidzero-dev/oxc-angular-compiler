//! Ensures that there are no known control flow directives (such as `*ngIf` and `*ngFor`)
//! used in a template of a *standalone* component without importing a corresponding directive
//! or the `CommonModule`. Returns diagnostics for the cases when such directives are not imported.
//!
//! Note: this check only handles the cases when structural directive syntax is used (e.g. `*ngIf`).
//! Regular binding syntax (e.g. `[ngIf]`) is handled separately in type checker and treated as a
//! hard error instead of a warning.

use oxc_angular_binder::changes::Change;
use oxc_angular_binder::t2_api::{DirectiveId, DirectiveOwner, MatchSource};
use oxc_angular_compiler::ast::r3::{R3Node, R3Template, R3TemplateAttr};
use oxc_span::Span;

use crate::extended::api::{CheckedTemplate, TemplateContext, VisitedNode};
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

/// The directives of the symbol of a template (`TemplateTypeChecker.getSymbolOfNode`): those that
/// the type-check block has a variable for. The type checker finds these by their span, which is
/// the same for the element with the `*`.
pub(super) fn directives_of_symbol(
    template: &CheckedTemplate<'_, '_>,
    node: &R3Template<'_>,
) -> Vec<DirectiveId> {
    let element = node.children.first().and_then(|child| match child {
        R3Node::Element(element) => Some(&**element),
        _ => None,
    });
    let element = element.filter(|element| element.source_span == node.source_span);
    let has_hosts = !template.changes.has(Change::DirectivesOfSymbols);
    let mut found = Vec::new();
    for owner in std::iter::once(node.into()).chain(element.map(DirectiveOwner::Element)) {
        let directives = template.bound.get_directives_of_node(owner).unwrap_or_default();
        for (at, &directive) in directives.iter().enumerate() {
            if !template.declared.contains(&(owner.key(), directive)) {
                continue;
            }
            found.push(directive);
            if has_hosts {
                // They are before the directive that has them.
                let before = directives[..at].iter().rev().copied();
                found.extend(before.take_while(|&id| {
                    template.bound.directive(id).match_source == MatchSource::HostDirective
                }));
            }
        }
    }
    found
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
    let span = ctx.template.offsets.moved_span(span);
    let message = format!(
        "The `*{name}` directive was used in the template, \
         but neither the `{directive}` directive nor the `CommonModule` was imported. \
         Use Angular's built-in control flow {built_in} or \
         make sure that either the `{directive}` directive or the `CommonModule` \
         is included in the `@Component.imports` array of this component."
    );
    // If there are any directives matched on this node, the directive was imported: either as such
    // or another one with the same selector.
    if ctx.changes.has(Change::DirectivesOfTemplates) {
        let directives = ctx.template.bound.get_directives_of_node(DirectiveOwner::Template(node));
        if directives.is_none_or(<[_]>::is_empty) {
            ctx.report(span, &message);
        }
    } else if directives_of_symbol(ctx.template, node).is_empty() {
        ctx.report_if((SymbolQuery::Template, Question::Exists), (span, None), &message);
    }
}
