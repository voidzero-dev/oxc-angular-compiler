//! Ported from `@angular/compiler`, `src/typecheck/ops/variables.ts`.

use oxc_angular_binder::directive_matching::is_ng_template;
use oxc_angular_binder::t2_api::DirectiveOwner;
use oxc_angular_compiler::ast::r3::{R3Template, R3Variable};

use super::base::TcbOp;
use super::codegen::{
    Comments, TcbExpr, TcbIdentifier, declare_variable, push_span, push_var, statement_buffer,
};
use super::context::Context;
use super::scope::Scope;

/// A `TcbOp` which renders an implicit variable defined inside of a block (e.g. `$index` in a
/// `@for`).
///
/// Executing this operation returns a reference to the variable.
pub(crate) struct TcbBlockImplicitVariableOp<'t, 'a> {
    pub(crate) ty: &'static str,
    pub(crate) variable: &'t R3Variable<'a>,
}

impl<'t, 'a> TcbOp<'t, 'a> for TcbBlockImplicitVariableOp<'t, 'a> {
    const OPTIONAL: bool = true;

    fn execute(self, tcb: &mut Context<'_, 't, 'a>, scope: Scope) -> Option<TcbIdentifier> {
        let id = tcb.allocate_id();
        let name =
            TcbExpr::from(id).add_parse_span_info(tcb.offsets.moved_span(self.variable.key_span));
        let variable = declare_variable(&name, TcbExpr::new(self.ty))
            .add_parse_span_info(tcb.offsets.moved_span(self.variable.source_span));
        scope.add_statement(tcb, variable);
        Some(id)
    }
}

/// A `TcbOp` which creates an expression for particular let- `Variable` on a
/// `Template`'s context.
///
/// Executing this operation returns a reference to the variable variable (lol).
pub(crate) struct TcbTemplateVariableOp<'t, 'a> {
    pub(crate) template: &'t R3Template<'a>,
    pub(crate) variable: &'t R3Variable<'a>,
}

impl<'t, 'a> TcbOp<'t, 'a> for TcbTemplateVariableOp<'t, 'a> {
    const OPTIONAL: bool = false;

    fn execute(self, tcb: &mut Context<'_, 't, 'a>, scope: Scope) -> Option<TcbIdentifier> {
        // Look for a context variable for the template.
        let ctx = Scope::resolve_node(tcb, DirectiveOwner::Template(self.template));

        // The variables of a `*directive` have spans that are made from those of its bindings, and
        // the `let-` attributes of an `<ng-template>` their own.
        let is_moved = !self.template.tag_name.as_deref().is_some_and(is_ng_template);
        let offsets = tcb.offsets;
        let map = |span| if is_moved { offsets.moved_span(span) } else { offsets.span(span) };

        // Allocate an identifier for the Variable, and initialize it to a read of the variable
        // on the template context.
        let id = tcb.allocate_id();
        let mut source = statement_buffer();
        push_var(&mut source, id, Comments::of_span(map(self.variable.key_span)));
        if self.variable.value_span.is_some() {
            source.push('(');
        }
        ctx.push_to(&mut source);
        source.push('.');
        let value = self.variable.value.as_str();
        source.push_str(if value.is_empty() { "$implicit" } else { value });
        if let Some(span) = self.variable.value_span {
            push_span(&mut source, map(span));
            source.push(')');
        }
        let comments = Comments::of_span(map(self.variable.source_span));
        scope.add_statement(tcb, TcbExpr::with_comments(source, comments));
        Some(id)
    }
}

/// A `TcbOp` which renders a variable defined inside of block syntax (e.g. `@if (expr; as var) {}`).
///
/// Executing this operation returns the identifier which can be used to refer to the variable.
pub(crate) struct TcbBlockVariableOp<'t, 'a> {
    pub(crate) initializer: TcbExpr,
    /// Whether the initializer is in parentheses. Only an empty array is not.
    pub(crate) is_wrapped: bool,
    pub(crate) variable: &'t R3Variable<'a>,
}

impl<'t, 'a> TcbOp<'t, 'a> for TcbBlockVariableOp<'t, 'a> {
    const OPTIONAL: bool = false;

    fn execute(self, tcb: &mut Context<'_, 't, 'a>, scope: Scope) -> Option<TcbIdentifier> {
        let id = tcb.allocate_id();
        let mut source = statement_buffer();
        let key_span = tcb.offsets.moved_span(self.variable.key_span);
        push_var(&mut source, id, Comments::of_span(key_span));
        if self.is_wrapped {
            source.push('(');
        }
        self.initializer.print_to(&mut source);
        if self.is_wrapped {
            source.push(')');
            tcb.wrapped(self.initializer.comments());
        }
        let comments = Comments::of_span(tcb.offsets.moved_span(self.variable.source_span));
        scope.add_statement(tcb, TcbExpr::with_comments(source, comments));
        Some(id)
    }
}
