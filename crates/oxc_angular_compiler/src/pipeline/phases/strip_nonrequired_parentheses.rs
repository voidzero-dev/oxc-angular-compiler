//! Strip non-required parentheses phase.
//!
//! In most cases we can drop user-added parentheses from expressions. However, in some cases
//! parentheses are needed for the expression to be considered valid JavaScript or for TypeScript
//! to generate the correct output.
//!
//! This phase strips all parentheses except in the following situations where they are required:
//!
//! 1. **Unary in exponentiation base**: `-2 ** 3` is not valid JavaScript, but `(-2) ** 3` is.
//!
//! 2. **Nullish coalescing with logical operators**: `a ?? b && c` is not valid JavaScript,
//!    but `a ?? (b && c)` is. Also handles `(a ?? b) && c` for TypeScript compatibility.
//!
//! 3. **Ternary in nullish coalescing**: TypeScript generates incorrect code if parentheses
//!    are missing. `(a ? b : c) ?? d` must keep the parentheses.
//!
//! Before 22.2.1 Angular also dropped parentheses that are needed, which is not copied: those of
//! an arrow function that is an operand (`(a => b) && c` became `a => b && c`, another program), and
//! of `!`, `typeof` and `void` before `**` (`typeof a ** b` is a syntax error).
//!
//! Ported from Angular's `template/pipeline/src/phases/strip_nonrequired_parentheses.ts`.

use std::cell::RefCell;

use oxc_allocator::{Allocator, Box as ArenaBox};
use rustc_hash::FxHashSet as HashSet;

use crate::ast::expression::{AngularExpression, BinaryOperator};
use crate::ir::expression::{
    IrBinaryOperator, IrExpression, VisitorContextFlag, transform_expressions_in_create_op,
    transform_expressions_in_update_op, visit_expressions_in_create_op,
    visit_expressions_in_update_op,
};
use crate::ir::list::{CreateOpList, UpdateOpList};
use crate::pipeline::compilation::{ComponentCompilationJob, HostBindingCompilationJob};

/// Strips unnecessary parentheses from expressions.
///
/// This phase removes parentheses that don't affect the semantics of the expression,
/// while keeping those required for:
/// - Unary operators in exponentiation base
/// - Nullish coalescing with logical operators
/// - Ternary expressions in nullish coalescing
pub fn strip_nonrequired_parentheses(job: &mut ComponentCompilationJob<'_>) {
    let allocator = job.allocator;

    // Process all views
    for view in job.all_views_mut() {
        // Pass 1: Find required parentheses
        let required_parens = find_required_parens(&view.create, &view.update);

        // Pass 2: Strip non-required parentheses
        for op in view.create.iter_mut() {
            transform_expressions_in_create_op(
                op,
                &|expr, _flags| {
                    strip_parens_in_expression(expr, &required_parens, &allocator);
                },
                VisitorContextFlag::NONE,
            );
        }
        for op in view.update.iter_mut() {
            transform_expressions_in_update_op(
                op,
                &|expr, _flags| {
                    strip_parens_in_expression(expr, &required_parens, &allocator);
                },
                VisitorContextFlag::NONE,
            );
        }
    }
}

/// Finds the required parentheses in a unit's ops.
fn find_required_parens<'a>(
    create: &CreateOpList<'a>,
    update: &UpdateOpList<'a>,
) -> HashSet<*const ()> {
    let required = RefCell::new(HashSet::default());
    let check = |expr: &IrExpression<'a>, _flags: VisitorContextFlag| {
        check_ir_expression_for_required_parens(expr, &mut required.borrow_mut());
    };
    for op in create.iter() {
        visit_expressions_in_create_op(op, &check, VisitorContextFlag::NONE);
    }
    for op in update.iter() {
        visit_expressions_in_update_op(op, &check, VisitorContextFlag::NONE);
    }
    required.into_inner()
}

/// Checks whether the operands of an IR expression (not of the ones inside it) require
/// parentheses.
fn check_ir_expression_for_required_parens(
    expr: &IrExpression<'_>,
    required: &mut HashSet<*const ()>,
) {
    match expr {
        IrExpression::Ast(ast_expr) => {
            check_ast_expression_for_required_parens(ast_expr, required);
        }
        // IR-level binaries need the same "required parens" marking as
        // upstream's `o.BinaryOperatorExpr` walk.
        IrExpression::Binary(binary) => match binary.operator {
            IrBinaryOperator::Exponentiation => check_ir_exponentiation_parens(binary, required),
            IrBinaryOperator::NullishCoalesce => {
                check_ir_nullish_coalescing_parens(binary, required);
            }
            IrBinaryOperator::And | IrBinaryOperator::Or => {
                check_ir_and_or_parens(binary, required);
            }
            _ => {}
        },
        _ => {}
    }
}

/// Check an AST expression for binary operators that require parentheses.
fn check_ast_expression_for_required_parens(
    expr: &AngularExpression<'_>,
    required: &mut HashSet<*const ()>,
) {
    match expr {
        AngularExpression::Binary(binary) => {
            match binary.operation {
                BinaryOperator::Power => {
                    check_exponentiation_parens(expr, required);
                }
                BinaryOperator::NullishCoalescing => {
                    check_nullish_coalescing_parens(expr, required);
                }
                BinaryOperator::And | BinaryOperator::Or => {
                    check_and_or_parens(expr, required);
                }
                _ => {}
            }
            // Recursively check operands
            check_ast_expression_for_required_parens(&binary.left, required);
            check_ast_expression_for_required_parens(&binary.right, required);
        }
        AngularExpression::ParenthesizedExpression(paren) => {
            check_ast_expression_for_required_parens(&paren.expression, required);
        }
        AngularExpression::Conditional(cond) => {
            check_ast_expression_for_required_parens(&cond.condition, required);
            check_ast_expression_for_required_parens(&cond.true_exp, required);
            check_ast_expression_for_required_parens(&cond.false_exp, required);
        }
        AngularExpression::PropertyRead(prop) => {
            check_ast_expression_for_required_parens(&prop.receiver, required);
        }
        AngularExpression::SafePropertyRead(prop) => {
            check_ast_expression_for_required_parens(&prop.receiver, required);
        }
        AngularExpression::KeyedRead(keyed) => {
            check_ast_expression_for_required_parens(&keyed.receiver, required);
            check_ast_expression_for_required_parens(&keyed.key, required);
        }
        AngularExpression::SafeKeyedRead(keyed) => {
            check_ast_expression_for_required_parens(&keyed.receiver, required);
            check_ast_expression_for_required_parens(&keyed.key, required);
        }
        AngularExpression::Call(call) => {
            check_ast_expression_for_required_parens(&call.receiver, required);
            for arg in call.args.iter() {
                check_ast_expression_for_required_parens(arg, required);
            }
        }
        AngularExpression::SafeCall(call) => {
            check_ast_expression_for_required_parens(&call.receiver, required);
            for arg in call.args.iter() {
                check_ast_expression_for_required_parens(arg, required);
            }
        }
        AngularExpression::BindingPipe(pipe) => {
            check_ast_expression_for_required_parens(&pipe.exp, required);
            for arg in pipe.args.iter() {
                check_ast_expression_for_required_parens(arg, required);
            }
        }
        AngularExpression::Unary(unary) => {
            check_ast_expression_for_required_parens(&unary.expr, required);
        }
        AngularExpression::PrefixNot(prefix) => {
            check_ast_expression_for_required_parens(&prefix.expression, required);
        }
        AngularExpression::NonNullAssert(nna) => {
            check_ast_expression_for_required_parens(&nna.expression, required);
        }
        AngularExpression::LiteralArray(arr) => {
            for elem in arr.expressions.iter() {
                check_ast_expression_for_required_parens(elem, required);
            }
        }
        AngularExpression::LiteralMap(map) => {
            for val in map.values.iter() {
                check_ast_expression_for_required_parens(val, required);
            }
        }
        AngularExpression::Chain(chain) => {
            for expr in chain.expressions.iter() {
                check_ast_expression_for_required_parens(expr, required);
            }
        }
        AngularExpression::Interpolation(interp) => {
            for expr in interp.expressions.iter() {
                check_ast_expression_for_required_parens(expr, required);
            }
        }
        AngularExpression::TemplateLiteral(tl) => {
            for expr in tl.expressions.iter() {
                check_ast_expression_for_required_parens(expr, required);
            }
        }
        AngularExpression::TaggedTemplateLiteral(ttl) => {
            check_ast_expression_for_required_parens(&ttl.tag, required);
            for expr in ttl.template.expressions.iter() {
                check_ast_expression_for_required_parens(expr, required);
            }
        }
        AngularExpression::TypeofExpression(te) => {
            check_ast_expression_for_required_parens(&te.expression, required);
        }
        AngularExpression::VoidExpression(ve) => {
            check_ast_expression_for_required_parens(&ve.expression, required);
        }
        AngularExpression::SpreadElement(spread) => {
            check_ast_expression_for_required_parens(&spread.expression, required);
        }
        AngularExpression::ArrowFunction(arrow) => {
            check_ast_expression_for_required_parens(&arrow.body, required);
        }
        // Leaf expressions - no sub-expressions to check
        AngularExpression::Empty(_)
        | AngularExpression::ImplicitReceiver(_)
        | AngularExpression::ThisReceiver(_)
        | AngularExpression::LiteralPrimitive(_)
        | AngularExpression::RegularExpressionLiteral(_) => {}
    }
}

/// Checks if a unary operator in exponentiation base requires parentheses.
///
/// `-2 ** 3` is not valid JavaScript, but `(-2) ** 3` is valid.
fn check_exponentiation_parens(expr: &AngularExpression<'_>, required: &mut HashSet<*const ()>) {
    if let AngularExpression::Binary(binary) = expr {
        if binary.operation == BinaryOperator::Power {
            // Check if left side is a parenthesized unary expression. Angular checks
            // `!`, `typeof` and `void` too since 22.2.1.
            if let AngularExpression::ParenthesizedExpression(paren) = &binary.left {
                if matches!(
                    paren.expression,
                    AngularExpression::Unary(_)
                        | AngularExpression::PrefixNot(_)
                        | AngularExpression::TypeofExpression(_)
                        | AngularExpression::VoidExpression(_)
                ) {
                    // Mark this parenthesized expression as required
                    let ptr = paren as *const _ as *const ();
                    required.insert(ptr);
                }
            }
        }
    }
}

/// Checks if parentheses are required around nullish coalescing operands.
///
/// Required cases:
/// - `(a && b) ?? c` - logical and/or on left
/// - `a ?? (b && c)` - logical and/or on right
/// - `(a ? b : c) ?? d` - ternary on left
/// - `a ?? (b ? c : d)` - ternary on right
fn check_nullish_coalescing_parens(
    expr: &AngularExpression<'_>,
    required: &mut HashSet<*const ()>,
) {
    if let AngularExpression::Binary(binary) = expr {
        if binary.operation == BinaryOperator::NullishCoalescing {
            // Check left operand
            if let AngularExpression::ParenthesizedExpression(paren) = &binary.left {
                if is_logical_and_or(&paren.expression)
                    || matches!(paren.expression, AngularExpression::Conditional(_))
                {
                    let ptr = paren as *const _ as *const ();
                    required.insert(ptr);
                }
            }

            // Check right operand
            if let AngularExpression::ParenthesizedExpression(paren) = &binary.right {
                if is_logical_and_or(&paren.expression)
                    || matches!(paren.expression, AngularExpression::Conditional(_))
                {
                    let ptr = paren as *const _ as *const ();
                    required.insert(ptr);
                }
            }
        }
    }
}

/// Checks if parentheses are required for and/or operators with nullish coalescing.
///
/// Due to TypeScript issue #62307, we need to keep parentheses around `??` when
/// used with and/or operators: `(a ?? b) && c`.
fn check_and_or_parens(expr: &AngularExpression<'_>, required: &mut HashSet<*const ()>) {
    if let AngularExpression::Binary(binary) = expr {
        if binary.operation == BinaryOperator::And || binary.operation == BinaryOperator::Or {
            // Check if left operand is a parenthesized nullish coalescing
            if let AngularExpression::ParenthesizedExpression(paren) = &binary.left {
                if let AngularExpression::Binary(inner) = &paren.expression {
                    if inner.operation == BinaryOperator::NullishCoalescing {
                        let ptr = paren as *const _ as *const ();
                        required.insert(ptr);
                    }
                }
            }
        }
    }
}

/// Checks if an expression is a logical AND or OR operation.
fn is_logical_and_or(expr: &AngularExpression<'_>) -> bool {
    if let AngularExpression::Binary(binary) = expr {
        matches!(binary.operation, BinaryOperator::And | BinaryOperator::Or)
    } else {
        false
    }
}

/// `-2 ** 3` needs `(-2) ** 3` — mirror of [`check_exponentiation_parens`]
/// for IR expressions (`ir.Binary` carries the AST `Binary` hazard too).
fn check_ir_exponentiation_parens(
    binary: &crate::ir::expression::BinaryExpr<'_>,
    required: &mut HashSet<*const ()>,
) {
    if let IrExpression::Parenthesized(paren) = binary.lhs.as_ref()
        && ir_is_unary(&paren.expr)
    {
        required.insert(paren.as_ref() as *const _ as *const ());
    }
}

/// `(a && b) ?? c`, `a ?? (b && c)`, `(a ? b : c) ?? d` — mirror of
/// [`check_nullish_coalescing_parens`] for IR expressions.
fn check_ir_nullish_coalescing_parens(
    binary: &crate::ir::expression::BinaryExpr<'_>,
    required: &mut HashSet<*const ()>,
) {
    for operand in [binary.lhs.as_ref(), binary.rhs.as_ref()] {
        if let IrExpression::Parenthesized(paren) = operand
            && (ir_is_logical_and_or(&paren.expr) || ir_is_conditional(&paren.expr))
        {
            required.insert(paren.as_ref() as *const _ as *const ());
        }
    }
}

/// `(a ?? b) && c` — mirror of [`check_and_or_parens`] for IR expressions.
fn check_ir_and_or_parens(
    binary: &crate::ir::expression::BinaryExpr<'_>,
    required: &mut HashSet<*const ()>,
) {
    if let IrExpression::Parenthesized(paren) = binary.lhs.as_ref()
        && ir_is_nullish_coalesce(&paren.expr)
    {
        required.insert(paren.as_ref() as *const _ as *const ());
    }
}

/// The hazard checks see `AngularExpression` shapes at the AST level; at the
/// IR level the same operand may be an `IrExpression` or still a wrapped AST.
/// "Unary" here means every unary-precedence operator (`+`, `-`, `!`,
/// `typeof`, `void`) — all forbidden as the `**` base without parens.
/// Upstream checks only `UnaryOperatorExpr` because its emit round-trips
/// through the TypeScript printer; our emitter prints raw JS.
fn ir_is_unary(expr: &IrExpression<'_>) -> bool {
    match expr {
        // Look through nested parens: in `((-1)) ** 2` the outer wrapper is
        // the required one (the inner then strips to `(-1)`).
        IrExpression::Parenthesized(p) => ir_is_unary(&p.expr),
        IrExpression::Unary(u) => {
            // IrUnaryOperator::Spread is only ever a call argument, never a
            // `**` base — `(…x) ** 2` does not parse.
            u.operator != crate::ir::expression::IrUnaryOperator::Spread
        }
        IrExpression::Not(_) | IrExpression::Typeof(_) | IrExpression::Void(_) => true,
        IrExpression::Ast(ast) => matches!(
            ast.as_ref(),
            AngularExpression::Unary(_)
                | AngularExpression::PrefixNot(_)
                | AngularExpression::TypeofExpression(_)
                | AngularExpression::VoidExpression(_)
        ),
        _ => false,
    }
}

fn ir_is_logical_and_or(expr: &IrExpression<'_>) -> bool {
    match expr {
        IrExpression::Parenthesized(p) => ir_is_logical_and_or(&p.expr),
        IrExpression::Binary(b) => {
            matches!(b.operator, IrBinaryOperator::And | IrBinaryOperator::Or)
        }
        IrExpression::Ast(ast) => is_logical_and_or(ast),
        _ => false,
    }
}

fn ir_is_conditional(expr: &IrExpression<'_>) -> bool {
    match expr {
        IrExpression::Parenthesized(p) => ir_is_conditional(&p.expr),
        IrExpression::Ternary(_) => true,
        IrExpression::Ast(ast) => matches!(ast.as_ref(), AngularExpression::Conditional(_)),
        _ => false,
    }
}

fn ir_is_nullish_coalesce(expr: &IrExpression<'_>) -> bool {
    match expr {
        IrExpression::Parenthesized(p) => ir_is_nullish_coalesce(&p.expr),
        IrExpression::Binary(b) => b.operator == IrBinaryOperator::NullishCoalesce,
        IrExpression::Ast(ast) => {
            matches!(ast.as_ref(), AngularExpression::Binary(b) if b.operation == BinaryOperator::NullishCoalescing)
        }
        _ => false,
    }
}

/// Strip non-required parentheses from an IR expression.
fn strip_parens_in_expression<'a>(
    expr: &mut IrExpression<'a>,
    required: &HashSet<*const ()>,
    allocator: &'a Allocator,
) {
    // Handle AST-level parenthesized expressions
    if let IrExpression::Ast(ast_expr) = expr {
        if let AngularExpression::ParenthesizedExpression(paren) = ast_expr.as_ref() {
            let ptr = paren as *const _ as *const ();
            if !required.contains(&ptr) {
                // We need to unwrap the AST parentheses
                // This is tricky because we need to clone the inner expression
                let inner_cloned =
                    crate::ir::expression::clone_angular_expression(&paren.expression, &allocator);
                *expr = IrExpression::Ast(ArenaBox::new_in(inner_cloned, &allocator));
            }
        }
    }

    // Handle IR-level parenthesized expressions the same way. Upstream has a
    // single expression tree, so its strip pass covers these; our pipe-aware
    // ingest produces `IrExpression::Parenthesized` (e.g. `(a | async) || b`),
    // which used to be invisible here — the emitter dropped the parens.
    if let IrExpression::Parenthesized(paren) = expr {
        let ptr = paren.as_ref() as *const _ as *const ();
        if !required.contains(&ptr) {
            let inner =
                std::mem::replace(paren.expr.as_mut(), IrExpression::empty(allocator, None));
            *expr = inner;
        }
    }
}

/// Strips non-required parentheses for host binding compilation.
///
/// Host version - only processes the root unit (no embedded views).
pub fn strip_nonrequired_parentheses_for_host(job: &mut HostBindingCompilationJob<'_>) {
    let allocator = job.allocator;

    // Pass 1: Find required parentheses
    let required_parens = find_required_parens(&job.root.create, &job.root.update);

    // Pass 2: Strip non-required parentheses
    for op in job.root.create.iter_mut() {
        transform_expressions_in_create_op(
            op,
            &|expr, _flags| {
                strip_parens_in_expression(expr, &required_parens, &allocator);
            },
            VisitorContextFlag::NONE,
        );
    }
    for op in job.root.update.iter_mut() {
        transform_expressions_in_update_op(
            op,
            &|expr, _flags| {
                strip_parens_in_expression(expr, &required_parens, &allocator);
            },
            VisitorContextFlag::NONE,
        );
    }
}
