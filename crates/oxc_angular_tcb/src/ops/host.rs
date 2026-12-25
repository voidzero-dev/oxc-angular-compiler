//! Ported from `@angular/compiler`, `src/typecheck/ops/host.ts`.

use oxc_angular_compiler::ast::r3::R3HostElement;

use super::base::TcbOp;
use super::codegen::{Comments, TcbExpr, TcbIdentifier, push_var};
use super::context::Context;
use super::scope::Scope;

/// A `TcbOp` which creates an expression for a the host element of a directive.
///
/// Executing this operation returns a reference to the element variable.
pub(crate) struct TcbHostElementOp<'t, 'a> {
    pub(crate) element: &'t R3HostElement<'a>,
}

impl<'t, 'a> TcbOp<'t, 'a> for TcbHostElementOp<'t, 'a> {
    const OPTIONAL: bool = true;

    fn execute(self, tcb: &mut Context<'_, 't, 'a>, scope: Scope) -> Option<TcbIdentifier> {
        let id = tcb.allocate_id();
        let mut source = String::new();
        push_var(&mut source, id, Comments::NONE);
        source.push_str("document.createElement(");
        if self.element.tag_names.len() != 1 {
            source.push_str("null! as ");
        }
        for (index, name) in self.element.tag_names.iter().enumerate() {
            if index > 0 {
                source.push_str(" | ");
            }
            source.push('"');
            source.push_str(name);
            source.push('"');
        }
        source.push(')');
        Comments::of_span(tcb.offsets.span(self.element.source_span)).push_to(&mut source);
        scope.add_statement(tcb, TcbExpr::new(source));
        Some(id)
    }
}
