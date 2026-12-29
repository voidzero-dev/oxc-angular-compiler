//! Shared utilities for the reify phase.

use oxc_allocator::{Box, Vec as OxcVec};
use oxc_span::Span;
use oxc_str::Ident;

use crate::output::ast::{
    ExpressionStatement, InvokeFunctionExpr, LiteralArrayExpr, OutputExpression, OutputStatement,
    ReadPropExpr, ReadVarExpr,
};

/// Creates an instruction call statement.
pub fn create_instruction_call_stmt<'a>(
    allocator: &'a oxc_allocator::Allocator,
    core_namespace: &'a str,
    instruction: &'a str,
    args: OxcVec<'a, OutputExpression<'a>>,
) -> OutputStatement<'a> {
    // Create: i0.ɵɵinstruction(args)
    let fn_expr = OutputExpression::ReadProp(Box::new_in(
        ReadPropExpr {
            receiver: Box::new_in(
                OutputExpression::ReadVar(Box::new_in(
                    ReadVarExpr { name: Ident::from(core_namespace), source_span: None },
                    &allocator,
                )),
                &allocator,
            ),
            name: Ident::from(instruction),
            optional: false,
            source_span: None,
        },
        &allocator,
    ));

    let invoke = OutputExpression::InvokeFunction(Box::new_in(
        InvokeFunctionExpr {
            fn_expr: Box::new_in(fn_expr, &allocator),
            args,
            pure: false,
            optional: false,
            source_span: None,
        },
        &allocator,
    ));

    OutputStatement::Expression(Box::new_in(
        ExpressionStatement { expr: invoke, source_span: None },
        &allocator,
    ))
}

/// The instruction `call`, which the source map has at `source_span` of the template.
pub fn with_source_span(
    mut call: OutputExpression<'_>,
    source_span: Option<Span>,
) -> OutputExpression<'_> {
    if let OutputExpression::InvokeFunction(invoke) = &mut call {
        invoke.source_span = source_span;
    }
    call
}

/// Creates an instruction call expression (not statement).
pub fn create_instruction_call_expr<'a>(
    allocator: &'a oxc_allocator::Allocator,
    core_namespace: &'a str,
    instruction: &'a str,
    args: OxcVec<'a, OutputExpression<'a>>,
) -> OutputExpression<'a> {
    let fn_expr = OutputExpression::ReadProp(Box::new_in(
        ReadPropExpr {
            receiver: Box::new_in(
                OutputExpression::ReadVar(Box::new_in(
                    ReadVarExpr { name: Ident::from(core_namespace), source_span: None },
                    &allocator,
                )),
                &allocator,
            ),
            name: Ident::from(instruction),
            optional: false,
            source_span: None,
        },
        &allocator,
    ));

    OutputExpression::InvokeFunction(Box::new_in(
        InvokeFunctionExpr {
            fn_expr: Box::new_in(fn_expr, &allocator),
            args,
            pure: false,
            optional: false,
            source_span: None,
        },
        &allocator,
    ))
}

/// The most expressions an `ɵɵ*Interpolate1`-`8` instruction takes.
const MAX_CONSTANT_INTERPOLATION_ARITY: usize = 8;

/// The arguments an interpolation instruction takes for the interleaved strings and
/// expressions: the `*InterpolateV` instruction, used from nine expressions on, takes them
/// as one array.
///
/// Mirrors `callVariadicInstructionExpr` in Angular's `instruction.ts`.
pub fn create_variadic_interpolation_args<'a>(
    allocator: &'a oxc_allocator::Allocator,
    interpolation_args: OxcVec<'a, OutputExpression<'a>>,
    expr_count: usize,
) -> OxcVec<'a, OutputExpression<'a>> {
    if expr_count <= MAX_CONSTANT_INTERPOLATION_ARITY {
        return interpolation_args;
    }
    let array = OutputExpression::LiteralArray(Box::new_in(
        LiteralArrayExpr { entries: interpolation_args, source_span: None },
        &allocator,
    ));
    OxcVec::from_array_in([array], &allocator)
}

/// Creates a value interpolation expression (ɵɵinterpolate1-8 or ɵɵinterpolateV).
///
/// This is used for property/attribute bindings with interpolation like `[title]="Hello {{name}}"`.
/// The args should be strings and expressions interleaved: [s0, v0, s1, v1, s2, ...]
///
/// Unlike textInterpolate which is a statement, this returns an expression that can be
/// passed to ɵɵproperty, ɵɵattribute, etc.
pub fn create_value_interpolate_expr<'a>(
    allocator: &'a oxc_allocator::Allocator,
    core_namespace: &'a str,
    args: OxcVec<'a, OutputExpression<'a>>,
    expr_count: usize,
) -> OutputExpression<'a> {
    use crate::r3::identifiers::get_interpolate_instruction;
    create_instruction_call_expr(
        allocator,
        core_namespace,
        get_interpolate_instruction(expr_count),
        create_variadic_interpolation_args(allocator, args, expr_count),
    )
}
