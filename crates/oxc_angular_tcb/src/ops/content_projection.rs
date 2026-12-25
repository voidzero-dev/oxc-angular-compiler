//! Ported from `@angular/compiler`, `src/typecheck/ops/content_projection.ts`.

use oxc_angular_binder::changes::{Change, Changes};
use oxc_angular_binder::directive_matching::{
    CssSelector, SelectorMatcher, create_css_selector_from_node,
};
use oxc_angular_binder::t2_api::ElementOrTemplate;
use oxc_angular_compiler::ast::r3::R3Node;
use oxc_angular_compiler::is_js_whitespace;

use super::base::TcbOp;
use super::codegen::TcbIdentifier;
use super::context::Context;
use super::scope::Scope;
use crate::api::DiagnosticSeverity;
use crate::oob::{ControlFlowNode, OutOfBandDiagnosticCategory};

/// A `TcbOp` that finds and flags control flow nodes that interfere with content projection.
///
/// Context:
/// Control flow blocks try to emulate the content projection behavior of `*ngIf` and `*ngFor`
/// in order to reduce breakages when moving from one syntax to the other (see #52414), however the
/// approach only works if there's only one element at the root of the control flow expression.
/// This means that a stray sibling node (e.g. text) can prevent an element from being projected
/// into the right slot. The purpose of the `TcbOp` is to find any places where a node at the root
/// of a control flow expression *would have been projected* into a specific slot, if the control
/// flow node didn't exist.
pub(crate) struct TcbControlFlowContentProjectionOp<'t, 'a> {
    /// The children of the element or component.
    pub(crate) children: &'t [R3Node<'a>],
    pub(crate) ng_content_selectors: &'t [&'t str],
    pub(crate) component_name: &'t str,
}

impl<'t, 'a> TcbOp<'t, 'a> for TcbControlFlowContentProjectionOp<'t, 'a> {
    const OPTIONAL: bool = false;

    fn execute(self, tcb: &mut Context<'_, 't, 'a>, _scope: Scope) -> Option<TcbIdentifier> {
        let changes = tcb.config.changes;
        let control_flow_to_check = find_potential_control_flow_nodes(
            self.children,
            tcb.host_preserve_whitespaces,
            changes,
        );
        if control_flow_to_check.is_empty() {
            return None;
        }

        // We only need to account for `error` and `warning` since
        // this check won't be enabled for `suppress`.
        let category = match tcb.config.control_flow_preventing_content_projection {
            DiagnosticSeverity::Error => OutOfBandDiagnosticCategory::Error,
            _ => OutOfBandDiagnosticCategory::Warning,
        };

        let mut matcher = SelectorMatcher::new();
        for &selector in self.ng_content_selectors {
            // `*` is a special selector for the catch-all slot.
            if selector != "*" {
                matcher.add_selectables(CssSelector::parse(selector), selector);
            }
        }

        for (root, children) in control_flow_to_check {
            for child in children {
                let child = match child {
                    R3Node::Element(node) => ElementOrTemplate::Element(node),
                    R3Node::Template(node) => ElementOrTemplate::Template(node),
                    _ => continue,
                };
                let selector = create_css_selector_from_node(child, changes);
                matcher.match_selector(&selector, |_, original_selector| {
                    tcb.oob_recorder.control_flow_preventing_content_projection(
                        tcb.id,
                        category,
                        child,
                        self.component_name,
                        original_selector,
                        root,
                        tcb.host_preserve_whitespaces,
                    );
                });
            }
        }
        None
    }
}

/// The control flow nodes among `children` with more than one root node, and their children.
fn find_potential_control_flow_nodes<'t, 'a>(
    children: &'t [R3Node<'a>],
    preserves_whitespaces: bool,
    changes: Changes,
) -> Vec<(ControlFlowNode<'t, 'a>, &'t [R3Node<'a>])> {
    let mut result = Vec::new();
    let mut check = |node, children: &'t [R3Node<'a>]| {
        if should_check(children, preserves_whitespaces, changes) {
            result.push((node, children));
        }
    };

    for child in children {
        match child {
            R3Node::ForLoopBlock(child) => {
                check(ControlFlowNode::ForLoopBlock(child), &child.children);
                if let Some(empty) = &child.empty {
                    check(ControlFlowNode::ForLoopBlockEmpty(empty), &empty.children);
                }
            }
            R3Node::IfBlock(child) => {
                for branch in &child.branches {
                    check(ControlFlowNode::IfBlockBranch(branch), &branch.children);
                }
            }
            R3Node::SwitchBlock(child) => {
                for current in &child.groups {
                    check(ControlFlowNode::SwitchBlockCaseGroup(current), &current.children);
                }
            }
            // `@error` blocks aren't checked, because they don't copy the
            // tag name and attributes of their root node for content projection.
            R3Node::BoundaryBlock(child) if changes.has(Change::BoundariesInContentProjection) => {
                check(ControlFlowNode::BoundaryBlock(child), &child.children);
            }
            _ => {}
        }
    }
    result
}

fn should_check(children: &[R3Node<'_>], preserves_whitespaces: bool, changes: Changes) -> bool {
    // Check the number of root nodes while skipping empty text where relevant.
    let mut root_nodes = children.iter().filter(|child| match child {
        // `@let` declarations don't render anything so they don't affect content projection. And
        // upstream has no comments here.
        R3Node::LetDeclaration(_) => !changes.has(Change::LetsInContentProjection),
        R3Node::Comment(_) => false,
        // Normally `preserveWhitespaces` would have been accounted for during parsing, however
        // in `ngtsc/annotations/component/src/resources.ts#parseExtractedTemplate` we enable
        // `preserveWhitespaces` to preserve the accuracy of source maps diagnostics. This means
        // that we have to account for it here since the presence of text nodes affects the
        // content projection behavior.
        R3Node::Text(text) => preserves_whitespaces || !text.value.chars().all(is_js_whitespace),
        _ => true,
    });
    // Content projection will be affected if there's more than one root node.
    root_nodes.nth(1).is_some()
}
