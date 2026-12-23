//! Const expression collection phase.
//!
//! `ir.ConstCollectedExpr` may be present in any IR expression. This means that
//! expression needs to be lifted into the component const array, and replaced
//! with a reference to the const array at its usage site.
//!
//! This phase walks the IR and performs this transformation.
//!
//! Ported from Angular's `template/pipeline/src/phases/has_const_expression_collection.ts`.

use std::cell::RefCell;

use oxc_allocator::{Box, Vec};

use crate::ir::expression::{
    ConstReferenceExpr, IrExpression, VisitorContextFlag, transform_expressions_in_create_op,
    transform_expressions_in_update_op,
};
use crate::pipeline::compilation::{
    ComponentCompilationJob, ConstValue, ViewCompilationUnit, add_const,
};
use crate::pipeline::phases::reify::ir_expression::convert_ir_expression;

/// Collects constant expressions to the consts array.
///
/// This phase:
/// 1. Finds all ConstCollectedExpr in the IR
/// 2. Adds the wrapped expression to the const array, unless it has an equal one
/// 3. Replaces ConstCollectedExpr with ConstReference(index)
pub fn collect_const_expressions<'a>(job: &mut ComponentCompilationJob<'a>) {
    super::generate_arrow_functions::collect_arrow_functions(job);
    let allocator = job.allocator;
    let root_xref = job.root.xref;

    let consts = RefCell::new(std::mem::replace(&mut job.consts, Vec::new_in(&allocator)));
    let expressions = &job.expressions;
    let core_namespace = job.core_namespace.as_str();
    let collect = |expr: &mut IrExpression<'a>, _flags: VisitorContextFlag| {
        let IrExpression::ConstCollected(cc) = expr else { return };
        let value =
            convert_ir_expression(allocator, core_namespace, &cc.expr, expressions, root_xref);
        let index = add_const(&mut consts.borrow_mut(), ConstValue::Expression(value));
        let source_span = cc.source_span;
        *expr = IrExpression::ConstReference(Box::new_in(
            ConstReferenceExpr { index, source_span },
            &allocator,
        ));
    };

    process_view_const_expressions(&mut job.root, &collect);
    for view in job.views.values_mut() {
        process_view_const_expressions(view, &collect);
    }
    job.consts = consts.into_inner();
}

/// Process a single view's operations for const expression collection.
///
/// Angular's ops() generator iterates in this order:
/// 1. First: this.functions - ArrowFunctionExpr ops
/// 2. Then: this.create - Create ops
/// 3. Finally: this.update - Update ops
fn process_view_const_expressions<'a>(
    view: &mut ViewCompilationUnit<'a>,
    collect: &impl Fn(&mut IrExpression<'a>, VisitorContextFlag),
) {
    for func_ptr in view.functions.iter() {
        // SAFETY: function pointers are valid and point to ArrowFunctionExpr in the allocator
        let func = unsafe { &mut **func_ptr };
        for op in func.ops.iter_mut() {
            transform_expressions_in_update_op(op, collect, VisitorContextFlag::NONE);
        }
    }
    for op in view.create.iter_mut() {
        transform_expressions_in_create_op(op, collect, VisitorContextFlag::NONE);
    }
    for op in view.update.iter_mut() {
        transform_expressions_in_update_op(op, collect, VisitorContextFlag::NONE);
    }
}
