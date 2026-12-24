//! Ensures the left side of an optional chain operation is nullable.
//! Returns diagnostics for the cases where the operator is useless.
//! This check should only be used if `strictNullChecks` is enabled,
//! otherwise it would produce inaccurate results.

use oxc_angular_compiler::ast::expression::AngularExpression;

use super::nullish_coalescing_not_nullable::check;
use crate::extended::api::{TemplateContext, VisitedNode};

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
    check(
        ctx,
        node,
        receiver,
        no_unchecked_indexed_access,
        &format!(
            "The left side of this optional chain operation does not include 'null' or 'undefined' in its type, therefore {advice}"
        ),
    );
}
