//! Ported from `@angular/compiler`, `src/typecheck/expression.ts`.

use oxc_angular_binder::offsets::OffsetMap;
use oxc_angular_compiler::AngularExpression;

use crate::api::TypeCheckingConfig;
use crate::ops::codegen::TcbExpr;

/// Convert an expression to a `TcbExpr` directly, without going through an intermediate
/// `Expression` AST.
///
/// `maybe_resolve` is asked first for each node: it returns the translation of a node that stands
/// for something in the template, such as a variable. `offsets` are those of the template or of
/// the host element, whichever has the expression.
#[expect(clippy::todo, unused_variables, reason = "not ported yet")]
pub fn ast_to_tcb_expr<'t, 'a>(
    ast: &'t AngularExpression<'a>,
    maybe_resolve: &mut dyn FnMut(&'t AngularExpression<'a>) -> Option<TcbExpr>,
    config: &TypeCheckingConfig,
    offsets: &OffsetMap,
) -> TcbExpr {
    todo!("port astToTcbExpr")
}
