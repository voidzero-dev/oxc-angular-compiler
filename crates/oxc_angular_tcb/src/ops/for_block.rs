//! Ported from `@angular/compiler`, `src/typecheck/ops/for_block.ts`.

use oxc_angular_compiler::ast::r3::R3ForLoopBlock;
use oxc_span::Span;

use super::base::TcbOp;
use super::codegen::{TcbExpr, TcbIdentifier, push_span, push_statements_block};
use super::context::Context;
use super::expression::{ExpressionPlace, TcbExpressionTranslator, push_tcb_expression};
use super::scope::Scope;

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
        source.push_str(" of (");
        let comments = push_tcb_expression(&block.expression.ast, &mut source, tcb, scope);
        comments.push_to(&mut source);
        source.push_str(")!");
        tcb.wrapped(comments);
        let start = block.expression.absolute_offset;
        let length = block.expression.source.as_ref().map_or(0, |source| source.len());
        let end = start + u32::try_from(length).unwrap_or(u32::MAX);
        push_span(&mut source, tcb.offsets.moved_span(Span::new(start, end)));
        source.push_str(") {\n");

        // Upstream translates the tracking expression before the body.
        let track_expression = block.track_by.as_ref().map(|track_by| {
            let place = ExpressionPlace::ForLoopTrack(block);
            let mut track_expression = String::new();
            TcbExpressionTranslator::new(tcb, loop_scope, place)
                .translate(&track_by.ast, &mut track_expression)
                .push_to(&mut track_expression);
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
