//! Remove illegal track references phase.
//!
//! A tracking function only gets the index and the item, and reads the component through
//! `this`. The variables of the views around the repeater are not in its scope, so a read of
//! one would break at runtime. This phase replaces it with a call of `ɵɵinvalid()`.
//!
//! Ported from Angular's `template/pipeline/src/phases/remove_illegal_track_references.ts`.

use oxc_allocator::{Allocator, Box};
use oxc_str::Ident;

use crate::ir::expression::{
    IrExpression, VisitorContextFlag, transform_expressions_in_expression,
};
use crate::ir::ops::CreateOp;
use crate::output::ast::{InvokeFunctionExpr, OutputExpression, ReadPropExpr, ReadVarExpr};
use crate::pipeline::compilation::ComponentCompilationJob;
use crate::r3::Identifiers;

/// Replaces the variable reads in `track` expressions with `ɵɵinvalid()`.
///
/// Runs after the names are resolved: `$index` and the item are plain output variables by
/// then, so a `ReadVariable` that is left is an illegal read.
pub fn remove_illegal_track_references(job: &mut ComponentCompilationJob<'_>) {
    if job.angular_version.is_some_and(|v| !v.supports_invalid_instruction()) {
        return;
    }
    let allocator = job.allocator;
    let core_namespace = job.core_namespace;
    for view in job.all_views_mut() {
        for op in view.create.iter_mut() {
            let CreateOp::RepeaterCreate(repeater) = op else { continue };
            transform_expressions_in_expression(
                &mut repeater.track,
                &|expr, _flags| {
                    if matches!(expr, IrExpression::ReadVariable(_)) {
                        *expr = create_invalid_expr(allocator, core_namespace);
                    }
                },
                VisitorContextFlag::NONE,
            );
        }
    }
}

/// Creates `i0.ɵɵinvalid()`, which Angular's `ir.InvalidExpr` is reified to.
pub(super) fn create_invalid_expr<'a>(
    allocator: &'a Allocator,
    core_namespace: Ident<'a>,
) -> IrExpression<'a> {
    let namespace = OutputExpression::ReadVar(Box::new_in(
        ReadVarExpr { name: core_namespace, source_span: None },
        &allocator,
    ));
    let instruction = OutputExpression::ReadProp(Box::new_in(
        ReadPropExpr {
            receiver: Box::new_in(namespace, &allocator),
            name: Ident::from(Identifiers::INVALID),
            optional: false,
            source_span: None,
        },
        &allocator,
    ));
    IrExpression::OutputExpr(Box::new_in(
        OutputExpression::InvokeFunction(Box::new_in(
            InvokeFunctionExpr {
                fn_expr: Box::new_in(instruction, &allocator),
                args: oxc_allocator::Vec::new_in(&allocator),
                pure: false,
                optional: false,
                source_span: None,
            },
            &allocator,
        )),
        &allocator,
    ))
}
