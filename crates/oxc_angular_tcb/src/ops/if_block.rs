//! Ported from `@angular/compiler`, `src/typecheck/ops/if_block.ts`.

use oxc_angular_compiler::ast::r3::{R3IfBlock, R3IfBlockBranch};

use super::base::TcbOp;
use super::codegen::{Comments, Guard, TcbExpr, TcbIdentifier, push_statements_block};
use super::context::Context;
use super::expression::push_tcb_expression;
use super::scope::Scope;
use crate::expression::Precedence;

/// A `TcbOp` which renders an `if` template block as a TypeScript `if` statement.
///
/// Executing this operation returns nothing.
pub(crate) struct TcbIfBlockOp<'t, 'a> {
    pub(crate) block: &'t R3IfBlock<'a>,
}

impl<'t, 'a> TcbOp<'t, 'a> for TcbIfBlockOp<'t, 'a> {
    const OPTIONAL: bool = false;

    fn execute(self, tcb: &mut Context<'_, 't, 'a>, scope: Scope) -> Option<TcbIdentifier> {
        let mut source = String::new();
        // The scopes with the aliases of the branches.
        let mut expression_scopes = Vec::with_capacity(self.block.branches.len());

        for (index, branch) in self.block.branches.iter().enumerate() {
            if index > 0 {
                source.push_str(" else ");
            }

            // If the expression is null, it means that it's an `else` statement.
            if branch.expression.is_none() {
                source.push_str("{\n");
                self.push_branch(tcb, &mut source, scope, index, &expression_scopes);
                source.push('}');
                break;
            }

            // We process the expression first in the parent scope, but create a scope around the
            // block that the body will inherit from. We do this, because we need to declare a
            // separate variable for the case where the expression has an alias _and_ because we
            // need the processed expression when generating the guard for the body.
            let outer_scope = Scope::for_nodes(tcb, Some(scope), Some(branch.into()), &[], None);
            for statement in outer_scope.render(tcb) {
                scope.add_statement(tcb, statement);
            }
            expression_scopes.push(outer_scope);

            source.push_str("if (");
            push_condition(tcb, &mut source, branch, scope, outer_scope).push_to(&mut source);
            source.push_str(") {\n");
            self.push_branch(tcb, &mut source, outer_scope, index, &expression_scopes);
            source.push('}');
        }

        if !source.is_empty() {
            scope.add_statement(tcb, TcbExpr::new(source));
        }
        None
    }
}

impl<'t, 'a> TcbIfBlockOp<'t, 'a> {
    /// Appends the statements of the body of a branch.
    fn push_branch(
        &self,
        tcb: &mut Context<'_, 't, 'a>,
        out: &mut String,
        parent_scope: Scope,
        index: usize,
        expression_scopes: &[Scope],
    ) {
        let (children, guard) = if tcb.config.check_control_flow_bodies {
            let guard = self.generate_branch_guard(tcb, index, expression_scopes);
            (self.block.branches[index].children.as_slice(), guard)
        } else {
            (&[][..], None)
        };
        let scope = Scope::for_nodes(tcb, Some(parent_scope), None, children, guard);
        let statements = scope.render(tcb);
        push_statements_block(out, &statements, false);
    }

    fn generate_branch_guard(
        &self,
        tcb: &mut Context<'_, 't, 'a>,
        index: usize,
        expression_scopes: &[Scope],
    ) -> Option<Guard> {
        let changes = tcb.config.changes;
        let mut guards = Vec::with_capacity(expression_scopes.len());

        // Since event listeners are inside callbacks, type narrowing doesn't apply to them anymore.
        // To recreate the behavior, we generate an expression that negates all the values of the
        // branches _before_ the current one, and then we add the current branch's expression on
        // top. For example `@if (expr === 1) {} @else if (expr === 2) {} @else if (expr === 3)`,
        // the guard for the last expression will be `!(expr === 1) && !(expr === 2) && expr === 3`.
        //
        // Branches without an expression have no scope: that is the last one.
        for (at, (branch, &scope)) in self.block.branches.iter().zip(expression_scopes).enumerate()
        {
            let mut source = String::new();
            // The expressions of the preceding branches have to be negated
            // (e.g. `expr` becomes `!(expr)`) when comparing in the guard, except
            // for the branch's own expression which is preserved as is.
            if at != index {
                source.push_str("!(");
            }

            // We need to recreate the expression and mark it to be ignored for diagnostics,
            // because it was already checked as a part of the block's condition and we don't
            // want it to produce a duplicate diagnostic.
            let mut comments = push_condition(tcb, &mut source, branch, scope, scope);
            comments.ignores_diagnostics = true;
            comments.push_to(&mut source);
            let precedence = if at != index {
                source.push(')');
                Precedence::Other
            } else if branch.expression_alias.is_some() {
                Precedence::And
            } else {
                let expression = branch.expression.as_ref();
                expression.map_or(Precedence::Other, |it| Precedence::of(it, changes))
            };
            guards.push(Guard { source, precedence });
        }
        Guard::join(guards, Precedence::And, changes)
    }
}

/// Appends the expression of a branch, together with its alias if it has one.
fn push_condition<'t, 'a>(
    tcb: &mut Context<'_, 't, 'a>,
    out: &mut String,
    branch: &'t R3IfBlockBranch<'a>,
    scope: Scope,
    alias_scope: Scope,
) -> Comments {
    let Some(expression) = &branch.expression else { return Comments::NONE };
    let Some(alias) = &branch.expression_alias else {
        return push_tcb_expression(expression, out, tcb, scope);
    };
    out.push('(');
    push_tcb_expression(expression, out, tcb, scope).push_to(out);
    out.push_str(") && ");
    alias_scope.push_entity(tcb, alias.into(), out);
    Comments::NONE
}
