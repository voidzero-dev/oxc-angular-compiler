//! Nullish coalescing phase.
//!
//! Before v20.0.0-next.1 Angular compiled `a ?? b` to a conditional expression that reads `a`
//! through a temporary: `(tmp = a) !== null && tmp !== undefined ? tmp : b`.
//!
//! Ported from `template/pipeline/src/phases/nullish_coalescing.ts` of those versions.

use std::cell::Cell;

use oxc_allocator::{Allocator, Box};

use crate::ast::expression::{
    AbsoluteSourceSpan, AngularExpression, LiteralPrimitive, LiteralValue, ParseSpan,
};
use crate::ir::expression::{
    AssignTemporaryExpr, BinaryExpr, EmptyExpr, IrBinaryOperator, IrExpression, ReadTemporaryExpr,
    TernaryExpr, VisitorContextFlag, transform_expressions_in_create_op,
    transform_expressions_in_update_op,
};
use crate::ir::list::{CreateOpList, UpdateOpList};
use crate::ir::ops::XrefId;
use crate::pipeline::compilation::{ComponentCompilationJob, HostBindingCompilationJob};

/// Expands the nullish coalescing expressions of a template for a version that does not emit
/// them as they are.
pub fn generate_nullish_coalesce_expressions(job: &mut ComponentCompilationJob<'_>) {
    if job.angular_version.is_none_or(|v| v.emits_native_nullish_coalescing()) {
        return;
    }
    let next_xref_id = Cell::new(job.next_xref_id);
    let allocator = job.allocator;
    for view in job.all_views_mut() {
        expand_unit(allocator, &mut view.create, &mut view.update, &next_xref_id);
    }
    job.next_xref_id = next_xref_id.get();
}

/// Host version of [`generate_nullish_coalesce_expressions`].
pub fn generate_nullish_coalesce_expressions_for_host(job: &mut HostBindingCompilationJob<'_>) {
    if job.angular_version.is_none_or(|v| v.emits_native_nullish_coalescing()) {
        return;
    }
    let next_xref_id = Cell::new(job.next_xref_id);
    expand_unit(job.allocator, &mut job.root.create, &mut job.root.update, &next_xref_id);
    job.next_xref_id = next_xref_id.get();
}

fn expand_unit<'a>(
    allocator: &'a Allocator,
    create: &mut CreateOpList<'a>,
    update: &mut UpdateOpList<'a>,
    next_xref_id: &Cell<u32>,
) {
    for op in create.iter_mut() {
        transform_expressions_in_create_op(
            op,
            &|expr, _flags| expand(allocator, expr, next_xref_id),
            VisitorContextFlag::NONE,
        );
    }
    for op in update.iter_mut() {
        transform_expressions_in_update_op(
            op,
            &|expr, _flags| expand(allocator, expr, next_xref_id),
            VisitorContextFlag::NONE,
        );
    }
}

/// Replaces `lhs ?? rhs`. Its operands are expanded before it.
fn expand<'a>(allocator: &'a Allocator, expr: &mut IrExpression<'a>, next_xref_id: &Cell<u32>) {
    let IrExpression::Binary(binary) = expr else { return };
    if binary.operator != IrBinaryOperator::NullishCoalesce {
        return;
    }
    let xref = XrefId::new(next_xref_id.replace(next_xref_id.get() + 1));
    let empty = || IrExpression::Empty(Box::new_in(EmptyExpr { source_span: None }, &allocator));
    let lhs = std::mem::replace(binary.lhs.as_mut(), empty());
    let rhs = std::mem::replace(binary.rhs.as_mut(), empty());

    let assignment = IrExpression::AssignTemporary(Box::new_in(
        AssignTemporaryExpr {
            expr: Box::new_in(lhs, &allocator),
            xref,
            name: None,
            source_span: None,
        },
        &allocator,
    ));
    let read = || {
        IrExpression::ReadTemporary(Box::new_in(
            ReadTemporaryExpr { xref, name: None, source_span: None },
            &allocator,
        ))
    };
    let is_not_null = create_binary(
        allocator,
        IrBinaryOperator::NotIdentical,
        assignment,
        literal(allocator, LiteralValue::Null),
    );
    let is_not_undefined = create_binary(
        allocator,
        IrBinaryOperator::NotIdentical,
        read(),
        literal(allocator, LiteralValue::Undefined),
    );
    *expr = IrExpression::Ternary(Box::new_in(
        TernaryExpr {
            condition: Box::new_in(
                create_binary(allocator, IrBinaryOperator::And, is_not_null, is_not_undefined),
                &allocator,
            ),
            true_expr: Box::new_in(read(), &allocator),
            false_expr: Box::new_in(rhs, &allocator),
            source_span: None,
        },
        &allocator,
    ));
}

fn create_binary<'a>(
    allocator: &'a Allocator,
    operator: IrBinaryOperator,
    lhs: IrExpression<'a>,
    rhs: IrExpression<'a>,
) -> IrExpression<'a> {
    IrExpression::Binary(Box::new_in(
        BinaryExpr {
            operator,
            lhs: Box::new_in(lhs, &allocator),
            rhs: Box::new_in(rhs, &allocator),
            source_span: None,
        },
        &allocator,
    ))
}

fn literal<'a>(allocator: &'a Allocator, value: LiteralValue<'a>) -> IrExpression<'a> {
    IrExpression::Ast(Box::new_in(
        AngularExpression::LiteralPrimitive(Box::new_in(
            LiteralPrimitive {
                span: ParseSpan::new(0, 0),
                source_span: AbsoluteSourceSpan::new(0, 0),
                value,
            },
            &allocator,
        )),
        &allocator,
    ))
}
