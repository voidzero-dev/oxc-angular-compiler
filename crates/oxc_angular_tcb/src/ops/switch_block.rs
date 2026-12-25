//! Ported from `@angular/compiler`, `src/typecheck/ops/switch_block.ts`.

use std::borrow::Cow;

use oxc_angular_compiler::ast::r3::{R3SwitchBlock, R3SwitchBlockCaseGroup};

use super::base::TcbOp;
use super::codegen::{TcbExpr, TcbIdentifier, push_statements_block};
use super::context::Context;
use super::expression::push_tcb_expression;
use super::scope::Scope;
use crate::expression::is_wrapped_operand;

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
                let is_wrapped = is_wrapped_operand(&self.block.expression, tcb.config.changes);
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
    ) -> Option<String> {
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
        let (operator, separator) =
            if has_default { (" !== ", ") && (") } else { (" === ", ") || (") };
        let groups = self.block.groups.iter();
        let compared = groups.filter(|current| std::ptr::eq(*current, group) != has_default);
        let cases = compared.flat_map(|group| &group.cases);
        let expressions: Vec<_> = cases.filter_map(|case| case.expression.as_ref()).collect();

        // Each further comparison puts those before it in parentheses.
        let mut guard = "(".repeat(expressions.len().checked_sub(1)?);
        for (index, expression) in expressions.into_iter().enumerate() {
            if index > 0 {
                guard.push_str(separator);
            }
            guard.push_str(switch_value);
            guard.push_str(operator);
            let is_wrapped = is_wrapped_operand(expression, tcb.config.changes);
            if is_wrapped {
                guard.push('(');
            }
            // The expression needs to be ignored for diagnostics since it has been checked already.
            let mut comments = push_tcb_expression(expression, &mut guard, tcb, scope);
            comments.ignores_diagnostics = true;
            comments.push_to(&mut guard);
            if is_wrapped {
                guard.push(')');
            }
            if index > 0 {
                guard.push(')');
            }
        }
        Some(guard)
    }
}
