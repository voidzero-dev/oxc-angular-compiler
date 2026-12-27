//! Ported from `@angular/compiler`, `src/typecheck/ops/switch_block.ts`.

use std::borrow::Cow;

use oxc_angular_binder::changes::Change;
use oxc_angular_compiler::ast::r3::{R3SwitchBlock, R3SwitchBlockCaseGroup};

use super::base::TcbOp;
use super::codegen::{Guard, TcbExpr, TcbIdentifier, push_statements_block};
use super::context::Context;
use super::expression::push_tcb_expression;
use super::scope::Scope;
use crate::expression::Precedence;

/// A `TcbOp` which renders a `switch` block as a TypeScript `switch` statement.
///
/// Executing this operation returns nothing.
pub(crate) struct TcbSwitchOp<'t, 'a> {
    pub(crate) block: &'t R3SwitchBlock<'a>,
}

impl<'t, 'a> TcbOp<'t, 'a> for TcbSwitchOp<'t, 'a> {
    const OPTIONAL: bool = false;

    fn execute(self, tcb: &mut Context<'_, 't, 'a>, scope: Scope) -> Option<TcbIdentifier> {
        let mut switch_expression = String::new();
        push_tcb_expression(&self.block.expression, &mut switch_expression, tcb, scope)
            .push_to(&mut switch_expression);

        let mut source = format!("switch ({switch_expression}) {{ ");
        let mut is_first = true;
        let mut start_clause = |source: &mut String| {
            if !std::mem::take(&mut is_first) {
                source.push('\n');
            }
        };

        for group in &self.block.groups {
            let (children, guard) = if tcb.config.check_control_flow_bodies {
                // TypeScript adds the parentheses before `Change::OperandsAsText`.
                let changes = tcb.config.changes;
                let is_wrapped = !changes.has(Change::OperandsAsText)
                    && Precedence::of(&self.block.expression, changes)
                        .is_wrapped_before(Precedence::Equality);
                let switch_value = if is_wrapped {
                    Cow::Owned(format!("({switch_expression})"))
                } else {
                    Cow::Borrowed(&*switch_expression)
                };
                let guard = self.generate_guard(tcb, scope, group, &switch_value);
                (group.children.as_slice(), guard)
            } else {
                (&[][..], None)
            };
            let clause_scope = Scope::for_nodes(tcb, Some(scope), None, children, guard);
            let statements = clause_scope.render(tcb);

            for (index, switch_case) in group.cases.iter().enumerate() {
                start_clause(&mut source);
                if let Some(expression) = &switch_case.expression {
                    source.push_str("case ");
                    push_tcb_expression(expression, &mut source, tcb, scope).push_to(&mut source);
                    source.push_str(": ");
                } else {
                    source.push_str("default: ");
                }
                if index == group.cases.len() - 1 {
                    push_statements_block(&mut source, &statements, true);
                    source.push_str("break; ");
                }
            }
        }

        if let Some(check) = &self.block.exhaustive_check {
            let expression = check.expression.as_ref().unwrap_or(&self.block.expression);
            let mut switch_value = String::new();
            push_tcb_expression(expression, &mut switch_value, tcb, scope)
                .push_to(&mut switch_value);
            start_clause(&mut source);
            source.push_str("default: const tcbExhaustive");
            tcb.allocate_id().push_to(&mut source);
            source.push_str(": never = ");
            source.push_str(&switch_value);
            source.push(';');
        }

        source.push_str(" }");
        scope.add_statement(tcb, TcbExpr::new(source));
        None
    }
}

impl<'t, 'a> TcbSwitchOp<'t, 'a> {
    fn generate_guard(
        &self,
        tcb: &mut Context<'_, 't, 'a>,
        scope: Scope,
        group: &'t R3SwitchBlockCaseGroup<'a>,
        switch_value: &str,
    ) -> Option<Guard> {
        // For non-default cases, the guard needs to compare against the case value, e.g.
        // `switchExpression === caseExpression`.
        //
        // To fully narrow the type in the default case, we need to generate an expression that
        // negates the values of all of the other expressions. For example:
        // @switch (expr) {
        //   @case (1) {}
        //   @case (2) {}
        //   @default {}
        // }
        // Will produce the guard `expr !== 1 && expr !== 2`.
        let has_default = group.cases.iter().any(|case| case.expression.is_none());
        let (comparison, operator) =
            if has_default { (" !== ", Precedence::And) } else { (" === ", Precedence::Or) };
        let groups = self.block.groups.iter();
        let compared = groups.filter(|current| std::ptr::eq(*current, group) != has_default);
        let cases = compared.flat_map(|group| &group.cases);

        let changes = tcb.config.changes;
        let mut guards = Vec::new();
        for expression in cases.filter_map(|case| case.expression.as_ref()) {
            let mut source = String::from(switch_value);
            source.push_str(comparison);
            let is_wrapped = !changes.has(Change::OperandsAsText)
                && Precedence::of(expression, changes).is_wrapped_behind(Precedence::Equality);
            if is_wrapped {
                source.push('(');
            }
            // The expression needs to be ignored for diagnostics since it has been checked already.
            let mut comments = push_tcb_expression(expression, &mut source, tcb, scope);
            comments.ignores_diagnostics = true;
            comments.push_to(&mut source);
            if is_wrapped {
                source.push(')');
            }
            guards.push(Guard { source, precedence: Precedence::Equality });
        }
        Guard::join(guards, operator, changes)
    }
}
