//! Ported from `@angular/compiler`, `src/typecheck/ops/boundary.ts`.

use oxc_angular_compiler::ast::r3::{R3BoundaryBlock, R3Node};

use super::base::TcbOp;
use super::codegen::{TcbExpr, TcbIdentifier, push_statements_block};
use super::context::Context;
use super::expression::push_tcb_expression;
use super::scope::Scope;

/// A `TcbOp` which renders a `@boundary` block as a `try`/`catch` statement.
///
/// Executing this operation returns nothing.
pub(crate) struct TcbBoundaryOp<'t, 'a> {
    pub(crate) block: &'t R3BoundaryBlock<'a>,
}

impl<'t, 'a> TcbOp<'t, 'a> for TcbBoundaryOp<'t, 'a> {
    const OPTIONAL: bool = false;

    fn execute(self, tcb: &mut Context<'_, 't, 'a>, scope: Scope) -> Option<TcbIdentifier> {
        // 1. Render try body
        let has_error_blocks = !self.block.error_blocks.is_empty();
        let mut source = String::from(if has_error_blocks { "try " } else { "" });
        push_body(tcb, &mut source, scope, &self.block.children);

        // 2. Render catch clause if there are error blocks
        if has_error_blocks {
            // Create an inner block where we execute the chain of error branches
            let statements = self.generate_catch_branch(tcb, scope, 0);
            source.push_str(" catch (err) {\n");
            push_statements_block(&mut source, &statements, false);
            source.push('}');
        }
        scope.add_statement(tcb, TcbExpr::new(source));
        None
    }
}

impl<'t, 'a> TcbBoundaryOp<'t, 'a> {
    fn generate_catch_branch(
        &self,
        tcb: &mut Context<'_, 't, 'a>,
        scope: Scope,
        index: usize,
    ) -> Vec<TcbExpr> {
        let Some(error_block) = self.block.error_blocks.get(index) else { return Vec::new() };

        // Create a outerScope for the condition evaluation that declares the alias
        let outer_scope = Scope::for_nodes(tcb, Some(scope), Some(error_block.into()), &[], None);

        // Render alias declarations for the condition context
        let mut statements = outer_scope.render(tcb);

        // Evaluate the condition
        let mut source = String::new();
        if let Some(expression) = &error_block.expression {
            source.push_str("if (");
            push_tcb_expression(expression, &mut source, tcb, outer_scope).push_to(&mut source);
            source.push_str(") ");
        }

        // Body block scope inherits from outerScope (so it has the alias) but passes null as node
        // context to prevent re-declaring the alias inside the block body.
        push_body(tcb, &mut source, outer_scope, &error_block.children);

        // If there is no expression, it's a general fallback block. Upstream generates the branches
        // after it, which takes the names of their variables, and drops them.
        let next_branch = self.generate_catch_branch(tcb, scope, index + 1);
        if error_block.expression.is_some() && !next_branch.is_empty() {
            source.push_str(" else {\n");
            push_statements_block(&mut source, &next_branch, false);
            source.push('}');
        }
        statements.push(TcbExpr::new(source));
        statements
    }
}

/// Appends the block with the statements of `children`.
fn push_body<'t, 'a>(
    tcb: &mut Context<'_, 't, 'a>,
    out: &mut String,
    parent_scope: Scope,
    children: &'t [R3Node<'a>],
) {
    let children = if tcb.config.check_control_flow_bodies { children } else { &[] };
    let body_scope = Scope::for_nodes(tcb, Some(parent_scope), None, children, None);
    let statements = body_scope.render(tcb);
    out.push_str("{\n");
    push_statements_block(out, &statements, false);
    out.push('}');
}
