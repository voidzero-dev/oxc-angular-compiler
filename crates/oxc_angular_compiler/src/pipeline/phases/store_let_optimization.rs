//! Store let optimization phase.
//!
//! Removes the `ɵɵstoreLet` call of each `@let` that only its own view reads, and its
//! `ɵɵdeclareLet` too unless the value has a pipe: a pipe can use DI, which requires the
//! TNode that `ɵɵdeclareLet` creates.
//!
//! Ported from Angular's `template/pipeline/src/phases/store_let_optimization.ts`.

use std::cell::{Cell, RefCell};
use std::ptr::NonNull;

use rustc_hash::FxHashSet;

use crate::ir::expression::{
    EmptyExpr, IrExpression, VisitorContextFlag, transform_expressions_in_update_op,
    visit_expressions_in_create_op, visit_expressions_in_expression,
    visit_expressions_in_update_op,
};
use crate::ir::ops::{CreateOp, XrefId};
use crate::pipeline::compilation::{ComponentCompilationJob, HostBindingCompilationJob};

/// Removes any `storeLet` calls that aren't referenced outside of the current view.
pub fn optimize_store_let<'a>(job: &mut ComponentCompilationJob<'a>) {
    let has_let =
        job.all_views().any(|v| v.create.iter().any(|op| matches!(op, CreateOp::DeclareLet(_))));
    if !has_let {
        return;
    }

    // A `@let` can be read in a child view, by a listener or by an arrow function. The
    // visitors go into the handler ops, the `track` ops and the arrow functions, as
    // Angular's `unit.ops()` does.
    let used_externally = RefCell::new(FxHashSet::default());
    let collect = |expr: &IrExpression<'a>, _flags: VisitorContextFlag| {
        if let IrExpression::ContextLetReference(reference) = expr {
            used_externally.borrow_mut().insert(reference.target);
        }
    };
    for view in job.all_views() {
        for op in view.create.iter() {
            visit_expressions_in_create_op(op, &collect, VisitorContextFlag::NONE);
        }
        for op in view.update.iter() {
            visit_expressions_in_update_op(op, &collect, VisitorContextFlag::NONE);
        }
    }
    let used_externally = used_externally.into_inner();

    let allocator = job.allocator;
    let removes_declare_let =
        job.angular_version.is_none_or(|version| version.removes_unused_declare_let());
    let unused_declare_lets: RefCell<FxHashSet<XrefId>> = RefCell::new(FxHashSet::default());
    let optimize = |expr: &mut IrExpression<'a>, _flags: VisitorContextFlag| {
        // If a `@let` isn't used in other views, its value doesn't have to be stored.
        let IrExpression::StoreLet(store) = expr else { return };
        if used_externally.contains(&store.target) {
            return;
        }
        if removes_declare_let && !has_pipe(&store.value) {
            unused_declare_lets.borrow_mut().insert(store.target);
        }
        *expr = std::mem::replace(
            store.value.as_mut(),
            IrExpression::Empty(oxc_allocator::Box::new_in(
                EmptyExpr { source_span: None },
                &allocator,
            )),
        );
    };
    for op in job.root.update.iter_mut() {
        transform_expressions_in_update_op(op, &optimize, VisitorContextFlag::NONE);
    }
    for view in job.views.values_mut() {
        for op in view.update.iter_mut() {
            transform_expressions_in_update_op(op, &optimize, VisitorContextFlag::NONE);
        }
    }

    let unused_declare_lets = unused_declare_lets.into_inner();
    if unused_declare_lets.is_empty() {
        return;
    }
    remove_declare_lets(&mut job.root.create, &unused_declare_lets);
    for view in job.views.values_mut() {
        remove_declare_lets(&mut view.create, &unused_declare_lets);
    }
}

/// Whether an expression contains a pipe.
fn has_pipe(root: &IrExpression<'_>) -> bool {
    let result = Cell::new(false);
    visit_expressions_in_expression(
        root,
        &|expr, _flags| {
            if matches!(expr, IrExpression::PipeBinding(_) | IrExpression::PipeBindingVariadic(_)) {
                result.set(true);
            }
        },
        VisitorContextFlag::NONE,
    );
    result.get()
}

/// Removes the `declareLet` ops of the given declarations.
fn remove_declare_lets(create: &mut crate::ir::list::CreateOpList<'_>, unused: &FxHashSet<XrefId>) {
    let ops: Vec<_> = create
        .iter()
        .filter(|op| matches!(op, CreateOp::DeclareLet(declare) if unused.contains(&declare.xref)))
        .map(NonNull::from)
        .collect();
    for op in ops {
        // SAFETY: the pointer is to an op of this list, and each op is removed once.
        unsafe { create.remove(op) };
    }
}

/// Host bindings don't have `@let` declarations, so this phase has nothing to do for them.
pub fn optimize_store_let_for_host(_job: &mut HostBindingCompilationJob<'_>) {}
