//! Ported from `@angular/compiler`, `src/typecheck/ops/let.ts`.

use oxc_angular_compiler::ast::r3::R3LetDeclaration;

use super::base::TcbOp;
use super::codegen::{Comments, TcbExpr, TcbIdentifier, push_span};
use super::context::Context;
use super::expression::push_tcb_expression;
use super::scope::Scope;
use crate::expression::bare_empty_array;

/// A `TcbOp` which generates a constant for a `LetDeclaration`.
///
/// Executing this operation returns a reference to the `@let` declaration.
pub(crate) struct TcbLetDeclarationOp<'t, 'a> {
    pub(crate) node: &'t R3LetDeclaration<'a>,
}

impl<'t, 'a> TcbOp<'t, 'a> for TcbLetDeclarationOp<'t, 'a> {
    /// `@let` declarations are mandatory, because their expressions
    /// should be checked even if they aren't referenced anywhere.
    const OPTIONAL: bool = false;

    fn execute(self, tcb: &mut Context<'_, 't, 'a>, scope: Scope) -> Option<TcbIdentifier> {
        let id = tcb.allocate_id();
        let mut source = String::from("const ");
        id.push_to(&mut source);
        push_span(&mut source, tcb.offsets.span(self.node.name_span));
        source.push_str(" = ");
        if let Some(value) = bare_empty_array(&self.node.value, &tcb.config) {
            push_tcb_expression(value, &mut source, tcb, scope).push_to(&mut source);
        } else {
            // Value needs to be wrapped, because spans for the expressions inside of it can
            // be picked up incorrectly as belonging to the full variable declaration.
            source.push('(');
            let value_comments = push_tcb_expression(&self.node.value, &mut source, tcb, scope);
            value_comments.push_to(&mut source);
            source.push(')');
            tcb.wrapped(value_comments);
        }
        let comments = Comments::of_span(tcb.offsets.span(self.node.source_span));
        scope.add_statement(tcb, TcbExpr::with_comments(source, comments));
        Some(id)
    }
}
