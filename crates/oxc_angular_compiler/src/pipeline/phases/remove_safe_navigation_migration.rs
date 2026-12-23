//! Remove `$safeNavigationMigration(...)` markers phase.
//!
//! Finds calls to the `$safeNavigationMigration` builtin and replaces them with a
//! [`SafeNavigationMigrationExpr`] wrapper around the single argument, so that the
//! argument's safe reads later expand under legacy (`== null ? null`) semantics
//! even when the compilation targets native optional chaining. The wrapper is
//! unwrapped by the `expandSafeReads` phase.
//!
//! Like Angular, detection keys on the *unqualified* helper: the call receiver must
//! be a bare `LexicalRead("$safeNavigationMigration")`, never a property on some
//! object (`svc.$safeNavigationMigration(...)`, which is a legitimate user call).
//! Because this phase runs before `resolveNames` — the same point Angular runs it,
//! right after `deleteAnyCasts` — the helper is still an unresolved `LexicalRead`,
//! which only exists for unqualified references.
//!
//! Ported from Angular's `template/pipeline/src/phases/safe_navigation_migration.ts`.

use std::cell::Cell;

use oxc_allocator::Box as ArenaBox;
use oxc_diagnostics::OxcDiagnostic;

use crate::AngularVersion;
use crate::ir::expression::{
    IrExpression, SafeNavigationMigrationExpr, VisitorContextFlag,
    transform_expressions_in_create_op, transform_expressions_in_update_op,
};
use crate::pipeline::compilation::{ComponentCompilationJob, HostBindingCompilationJob};

use super::any_cast::builtin_call_args;

/// Replaces `$safeNavigationMigration(arg)` calls with a `SafeNavigationMigration`
/// wrapper around `arg`.
pub fn remove_safe_navigation_migration(job: &mut ComponentCompilationJob<'_>) {
    if !is_builtin(job.angular_version) {
        return;
    }
    let allocator = job.allocator;
    let wrong_argument_count = Cell::new(false);

    let view_xrefs: Vec<_> = job.all_views().map(|v| v.xref).collect();
    for xref in view_xrefs {
        if let Some(view) = job.view_mut(xref) {
            for op in view.create.iter_mut() {
                transform_expressions_in_create_op(
                    op,
                    &|expr, _flags| convert_marker(expr, &allocator, &wrong_argument_count),
                    VisitorContextFlag::NONE,
                );
            }
            for op in view.update.iter_mut() {
                transform_expressions_in_update_op(
                    op,
                    &|expr, _flags| convert_marker(expr, &allocator, &wrong_argument_count),
                    VisitorContextFlag::NONE,
                );
            }
        }
    }
    if wrong_argument_count.get() {
        job.diagnostics.push(argument_count_error());
    }
}

/// Whether the version knows the function. Before v22 it is a method of the component.
fn is_builtin(version: Option<AngularVersion>) -> bool {
    version.is_none_or(|v| v.supports_modern_optional_chaining())
}

/// What Angular throws for a call without exactly one argument.
fn argument_count_error() -> OxcDiagnostic {
    OxcDiagnostic::error(
        "The $safeNavigationMigration builtin function expects exactly one argument.",
    )
}

/// Convert a single `$safeNavigationMigration(arg)` call into a wrapper node.
///
/// Mirrors Angular's `convertSafeNavigationMigrationCall`. A call without exactly one argument
/// sets `wrong_argument_count`.
fn convert_marker<'a>(
    expr: &mut IrExpression<'a>,
    allocator: &'a oxc_allocator::Allocator,
    wrong_argument_count: &Cell<bool>,
) {
    // The optional call is one too in every version that has the function.
    let Some(args) = builtin_call_args(expr, "$safeNavigationMigration", true) else { return };
    if args.len() != 1 {
        wrong_argument_count.set(true);
        return;
    }
    let Some(arg) = args.pop() else { return };
    let source_span = match expr {
        IrExpression::ResolvedCall(call) => call.source_span,
        IrExpression::SafeInvokeFunction(call) => call.source_span,
        _ => None,
    };
    *expr = IrExpression::SafeNavigationMigration(ArenaBox::new_in(
        SafeNavigationMigrationExpr { expr: ArenaBox::new_in(arg, &allocator), source_span },
        &allocator,
    ));
}

/// Host-binding variant — only processes the root unit (no embedded views).
pub fn remove_safe_navigation_migration_for_host(job: &mut HostBindingCompilationJob<'_>) {
    if !is_builtin(job.angular_version) {
        return;
    }
    let allocator = job.allocator;
    let wrong_argument_count = Cell::new(false);
    for op in job.root.create.iter_mut() {
        transform_expressions_in_create_op(
            op,
            &|expr, _flags| convert_marker(expr, &allocator, &wrong_argument_count),
            VisitorContextFlag::NONE,
        );
    }
    for op in job.root.update.iter_mut() {
        transform_expressions_in_update_op(
            op,
            &|expr, _flags| convert_marker(expr, &allocator, &wrong_argument_count),
            VisitorContextFlag::NONE,
        );
    }
    if wrong_argument_count.get() {
        job.diagnostics.push(argument_count_error());
    }
}
