//! Ported from `@angular/compiler`, `src/typecheck/ops/intersection_observer.ts`.

use oxc_angular_compiler::AngularExpression;

use super::base::TcbOp;
use super::codegen::{TcbExpr, TcbIdentifier};
use super::context::Context;
use super::expression::push_tcb_expression;
use super::scope::Scope;

/// A `TcbOp` which can be used to type check the options of an `IntersectionObserver`.
pub(crate) struct TcbIntersectionObserverOp<'t, 'a> {
    pub(crate) options: &'t AngularExpression<'a>,
}

impl<'t, 'a> TcbOp<'t, 'a> for TcbIntersectionObserverOp<'t, 'a> {
    const OPTIONAL: bool = false;

    fn execute(self, tcb: &mut Context<'_, 't, 'a>, scope: Scope) -> Option<TcbIdentifier> {
        let mut source = String::from("new IntersectionObserver(null!, ");
        push_tcb_expression(self.options, &mut source, tcb, scope).push_to(&mut source);
        source.push(')');
        scope.add_statement(tcb, TcbExpr::new(source));
        None
    }
}
