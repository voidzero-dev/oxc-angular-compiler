//! Ported from `@angular/compiler`, `src/typecheck/ops/for_block.ts`.

use oxc_angular_binder::changes::Change;
use oxc_angular_compiler::ast::expression::ASTWithSource;
use oxc_angular_compiler::ast::r3::R3ForLoopBlock;

use super::base::TcbOp;
use super::codegen::{TcbExpr, TcbIdentifier, push_span, push_statements_block};
use super::context::Context;
use super::expression::{ExpressionPlace, TcbExpressionTranslator, push_tcb_expression};
use super::scope::Scope;
use crate::expression::{Operand, wrap_literal_map};

/// Appends the expression that a loop goes over.
fn push_collection<'t, 'a>(
    expression: &'t ASTWithSource<'a>,
    source: &mut String,
    tcb: &mut Context<'_, 't, 'a>,
    scope: Scope,
) {
    let changes = tcb.config.changes;
    let has_span = changes.has(Change::WrappedLoopExpressions);
    let is_wrapped = has_span
        || !changes.has(Change::OperandsAsText)
            && Operand::of(&expression.ast, changes) != Operand::LeftHandSide;

    if is_wrapped {
        source.push('(');
    }
    let comments = push_tcb_expression(&expression.ast, source, tcb, scope);
    comments.push_to(source);
    source.push_str(if is_wrapped { ")!" } else { "!" });
    if has_span {
        tcb.wrapped(comments);
        push_span(source, tcb.offsets.absolute_span(expression.source_span));
    }
}

/// A `TcbOp` which renders a `for` block as a TypeScript `for...of` loop.
///
/// Executing this operation returns nothing.
pub(crate) struct TcbForOfOp<'t, 'a> {
    pub(crate) block: &'t R3ForLoopBlock<'a>,
}

impl<'t, 'a> TcbOp<'t, 'a> for TcbForOfOp<'t, 'a> {
    const OPTIONAL: bool = false;

    fn execute(self, tcb: &mut Context<'_, 't, 'a>, scope: Scope) -> Option<TcbIdentifier> {
        let block = self.block;
        let children =
            if tcb.config.check_control_flow_bodies { block.children.as_slice() } else { &[] };
        let loop_scope = Scope::for_nodes(tcb, Some(scope), Some(block.into()), children, None);

        let mut source = String::from("for (const ");
        loop_scope.push_entity(tcb, (&block.item).into(), &mut source);
        push_span(&mut source, tcb.offsets.moved_span(block.item.key_span));

        // It's common to have a for loop over a nullable value (e.g. produced by the `async` pipe).
        // Add a non-null expression to allow such values to be assigned.
        source.push_str(" of ");
        push_collection(&block.expression, &mut source, tcb, scope);
        source.push_str(") {\n");

        // Upstream translates the tracking expression before the body.
        let track_expression = block.track_by.as_ref().map(|track_by| {
            let place = ExpressionPlace::ForLoopTrack(block);
            let mut track_expression = String::new();
            TcbExpressionTranslator::new(tcb, loop_scope, place)
                .translate(&track_by.ast, &mut track_expression)
                .push_to(&mut track_expression);
            wrap_literal_map(&mut track_expression, 0);
            track_expression
        });

        let statements = loop_scope.render(tcb);
        push_statements_block(&mut source, &statements, false);
        if let Some(track_expression) = track_expression {
            source.push_str(&track_expression);
            source.push_str(";\n");
        }
        source.push_str(" }");
        scope.add_statement(tcb, TcbExpr::new(source));
        None
    }
}
