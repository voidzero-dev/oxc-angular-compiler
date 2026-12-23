//! Ported from `@angular/compiler`, `src/typecheck/ops/selectorless.ts`.

use oxc_angular_compiler::ast::r3::R3Component;

use super::base::TcbOp;
use super::codegen::{Comments, TcbExpr, TcbIdentifier, push_var};
use super::context::Context;
use super::scope::Scope;

/// The name of the element of a component. Without one it is `ng-component`, until the logic for
/// the fallback is designed.
pub(crate) fn get_component_tag_name<'t>(node: &'t R3Component<'_>) -> &'t str {
    node.tag_name.as_deref().filter(|name| !name.is_empty()).unwrap_or("ng-component")
}

/// A `TcbOp` which creates an expression for a native DOM element from a `Component`.
///
/// Executing this operation returns a reference to the element variable.
pub(crate) struct TcbComponentNodeOp<'t, 'a> {
    pub(crate) component: &'t R3Component<'a>,
}

impl<'t, 'a> TcbOp<'t, 'a> for TcbComponentNodeOp<'t, 'a> {
    const OPTIONAL: bool = true;

    fn execute(self, tcb: &mut Context<'_, 't, 'a>, scope: Scope) -> Option<TcbIdentifier> {
        let id = tcb.allocate_id();
        let mut source = String::new();
        push_var(&mut source, id, Comments::NONE);
        source.push_str("document.createElement(\"");
        source.push_str(get_component_tag_name(self.component));
        source.push_str("\")");
        Comments::of_span(tcb.offsets.span(self.component.start_source_span)).push_to(&mut source);
        scope.add_statement(tcb, TcbExpr::new(source));
        Some(id)
    }
}
