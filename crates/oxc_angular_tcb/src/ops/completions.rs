//! Ported from `@angular/compiler`, `src/typecheck/ops/completions.ts`.

use super::base::TcbOp;
use super::codegen::{TcbExpr, TcbIdentifier};
use super::context::Context;
use super::scope::Scope;
use crate::comments::ExpressionIdentifier;

/// A `TcbOp` which generates a completion point for the component context.
///
/// This completion point looks like `this. ;` in the TCB output, and does not produce diagnostics.
/// TypeScript autocompletion APIs can be used at this completion point (after the '.') to produce
/// autocompletion results of properties and methods from the template's component context.
pub(crate) struct TcbComponentContextCompletionOp;

impl<'t, 'a> TcbOp<'t, 'a> for TcbComponentContextCompletionOp {
    const OPTIONAL: bool = false;

    fn execute(self, tcb: &mut Context<'_, 't, 'a>, scope: Scope) -> Option<TcbIdentifier> {
        let ctx = TcbExpr::new("this.")
            .mark_ignore_diagnostics()
            .add_expression_identifier(ExpressionIdentifier::ComponentCompletion, None);
        scope.add_statement(tcb, ctx);
        None
    }
}
