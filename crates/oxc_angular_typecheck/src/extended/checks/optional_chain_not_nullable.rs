//! Ensures the left side of an optional chain operation is nullable.
//! Returns diagnostics for the cases where the operator is useless.
//! This check should only be used if `strictNullChecks` is enabled,
//! otherwise it would produce inaccurate results.

use oxc_angular_binder::changes::Change;
use oxc_angular_compiler::ast::expression::AngularExpression;

use super::nullish_coalescing_not_nullable::check;
use crate::extended::api::{TemplateContext, VisitedNode, is_access_from_unchecked_index};

pub fn visit_node(
    ctx: &mut TemplateContext<'_, '_, '_>,
    node: VisitedNode<'_, '_>,
    no_unchecked_indexed_access: bool,
) {
    let VisitedNode::Expression(node) = node else { return };
    let (receiver, advice) = match node {
        AngularExpression::SafePropertyRead(read) => {
            (&read.receiver, "the '?.' operator can be replaced with the '.' operator")
        }
        AngularExpression::SafeCall(call) => {
            (&call.receiver, "the '?.' operator can be safely removed")
        }
        AngularExpression::SafeKeyedRead(read) => {
            (&read.receiver, "the '?.' operator can be safely removed")
        }
        _ => return,
    };
    let is_checked = if ctx.changes.has(Change::NullishChecksFollowIndexedAccess) {
        no_unchecked_indexed_access || !is_access_from_unchecked_index(receiver)
    } else {
        !ctx.changes.has(Change::OptionalChainsOfIndexedAccess)
            || no_unchecked_indexed_access
            || !matches!(receiver, AngularExpression::KeyedRead(_))
    };
    if !is_checked {
        return;
    }
    let end = if ctx.changes.has(Change::ExtendedDiagnosticLinks) { "" } else { "." };
    check(
        ctx,
        node,
        receiver,
        &format!(
            "The left side of this optional chain operation does not include 'null' or 'undefined' in its type, therefore {advice}{end}"
        ),
    );
}
