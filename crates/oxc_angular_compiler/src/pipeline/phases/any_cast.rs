//! Any cast deletion phase.
//!
//! Find any function calls to `$any`, excluding `this.$any`, and delete them,
//! since they have no runtime effects.
//!
//! Ported from Angular's `template/pipeline/src/phases/any_cast.ts`.

use std::cell::Cell;

use oxc_allocator::Vec as ArenaVec;
use oxc_diagnostics::OxcDiagnostic;

use crate::AngularVersion;
use crate::ir::expression::{
    IrExpression, VisitorContextFlag, transform_expressions_in_create_op,
    transform_expressions_in_update_op,
};
use crate::pipeline::compilation::{ComponentCompilationJob, HostBindingCompilationJob};

/// Removes $any() casts from template expressions.
///
/// The `$any()` function is a template type-cast that has no runtime effect.
/// This phase removes these calls, replacing them with their single argument.
///
/// Example:
/// - `$any(value)` → `value`
/// - `$any(obj.prop)` → `obj.prop`
pub fn delete_any_casts(job: &mut ComponentCompilationJob<'_>) {
    let optional_calls = calls_include_optional_ones(job.angular_version);
    let wrong_argument_count = Cell::new(false);
    for view in job.all_views_mut() {
        // Process create operations
        for op in view.create.iter_mut() {
            transform_expressions_in_create_op(
                op,
                &|expr, _flags| remove_any_cast(expr, optional_calls, &wrong_argument_count),
                VisitorContextFlag::NONE,
            );
        }

        // Process update operations
        for op in view.update.iter_mut() {
            transform_expressions_in_update_op(
                op,
                &|expr, _flags| remove_any_cast(expr, optional_calls, &wrong_argument_count),
                VisitorContextFlag::NONE,
            );
        }
    }
    if wrong_argument_count.get() {
        job.diagnostics.push(argument_count_error());
    }
}

/// What Angular throws for a `$any()` call without exactly one argument.
fn argument_count_error() -> OxcDiagnostic {
    OxcDiagnostic::error("The $any builtin function expects exactly one argument.")
}

/// Puts the argument of a `$any(arg)` call in the call's place.
///
/// A call without exactly one argument sets `wrong_argument_count`.
fn remove_any_cast(
    expr: &mut IrExpression<'_>,
    optional_calls: bool,
    wrong_argument_count: &Cell<bool>,
) {
    let Some(args) = builtin_call_args(expr, "$any", optional_calls) else { return };
    if args.len() != 1 {
        wrong_argument_count.set(true);
        return;
    }
    let Some(arg) = args.pop() else { return };
    *expr = arg;
}

/// The arguments of `expr` if it is a call of the builtin function `name`.
///
/// A builtin is called without a receiver, which is a `LexicalRead` until the `resolve_names`
/// phase: neither `this.$any(a)` nor `b.$any(a)` is one.
///
/// ```typescript
/// e instanceof o.InvokeFunctionExpr && e.fn instanceof ir.LexicalReadExpr && e.fn.name === '$any'
/// ```
///
/// `$any?.(a)` is an `InvokeFunctionExpr` too since v22 (see [`calls_include_optional_ones`]);
/// before, it was an `ir.SafeInvokeFunctionExpr`, so it called a method of the component.
pub(super) fn builtin_call_args<'b, 'a>(
    expr: &'b mut IrExpression<'a>,
    name: &str,
    optional_calls: bool,
) -> Option<&'b mut ArenaVec<'a, IrExpression<'a>>> {
    let (receiver, args) = match expr {
        IrExpression::ResolvedCall(call) => {
            let call = &mut **call;
            (&call.receiver, &mut call.args)
        }
        IrExpression::SafeInvokeFunction(call) if optional_calls => {
            let call = &mut **call;
            (&call.receiver, &mut call.args)
        }
        _ => return None,
    };
    matches!(receiver.as_ref(), IrExpression::LexicalRead(read) if read.name == name)
        .then_some(args)
}

/// Whether Angular's `InvokeFunctionExpr` stands for `f?.()` too, as since v22.
pub(super) fn calls_include_optional_ones(version: Option<AngularVersion>) -> bool {
    version.is_none_or(|v| v.supports_modern_optional_chaining())
}

/// Deletes any casts for host binding compilation.
///
/// Host version - only processes the root unit (no embedded views).
pub fn delete_any_casts_for_host(job: &mut HostBindingCompilationJob<'_>) {
    let optional_calls = calls_include_optional_ones(job.angular_version);
    let wrong_argument_count = Cell::new(false);

    // Process create operations
    for op in job.root.create.iter_mut() {
        transform_expressions_in_create_op(
            op,
            &|expr, _flags| remove_any_cast(expr, optional_calls, &wrong_argument_count),
            VisitorContextFlag::NONE,
        );
    }

    // Process update operations
    for op in job.root.update.iter_mut() {
        transform_expressions_in_update_op(
            op,
            &|expr, _flags| remove_any_cast(expr, optional_calls, &wrong_argument_count),
            VisitorContextFlag::NONE,
        );
    }

    if wrong_argument_count.get() {
        job.diagnostics.push(argument_count_error());
    }
}
