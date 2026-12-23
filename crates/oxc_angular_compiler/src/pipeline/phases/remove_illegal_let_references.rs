//! Remove illegal let references phase.
//!
//! It's not allowed to access a `@let` declaration before it has been defined.
//! This is enforced by template type checking, but can trip assertions in the pipeline.
//!
//! To avoid confusing errors in JIT mode (where type checking isn't running),
//! this phase detects illegal forward references and replaces them with `ɵɵinvalid()`
//! (`undefined` before v22.3.0-next.4).
//!
//! ## Illegal @let References
//!
//! Forward references to @let variables are illegal:
//! ```html
//! <!-- Error: Cannot reference 'x' before it's declared -->
//! <p>{{x}}</p>
//! @let x = 42;
//! ```
//!
//! Ported from Angular's `template/pipeline/src/phases/remove_illegal_let_references.ts`.

use oxc_allocator::{Allocator, Box};
use oxc_str::Ident;

use crate::ast::expression::{
    AbsoluteSourceSpan, AngularExpression, LiteralPrimitive, LiteralValue, ParseSpan,
};
use crate::ir::enums::SemanticVariableKind;
use crate::ir::expression::{IrExpression, VisitorContextFlag, transform_expressions_in_update_op};
use crate::ir::ops::{UpdateOp, XrefId};
use crate::pipeline::compilation::ComponentCompilationJob;

use super::remove_illegal_track_references::create_invalid_expr;

/// Removes illegal @let forward references by replacing them with `ɵɵinvalid()`.
///
/// This phase runs after `generate_local_let_references` which converts
/// `StoreLet` ops to `Variable` ops with `StoreLetExpr` initializers.
///
/// For each such Variable op, we walk backwards through all preceding ops
/// and replace any `LexicalRead` with the same name.
pub fn remove_illegal_let_references(job: &mut ComponentCompilationJob<'_>) {
    let supports_invalid_instruction =
        job.angular_version.is_none_or(|v| v.supports_invalid_instruction());
    let core_namespace = job.core_namespace;

    // Collect view xrefs first to avoid borrow issues
    let view_xrefs: Vec<XrefId> = job.all_views().map(|v| v.xref).collect();

    for view_xref in view_xrefs {
        // First pass: collect let variable names from Variable ops
        let let_names: Vec<Ident<'_>> = {
            let view = match job.view(view_xref) {
                Some(v) => v,
                None => continue,
            };

            let mut names = Vec::new();
            for op in view.update.iter() {
                if let UpdateOp::Variable(var) = op {
                    // Check if this is an Identifier variable with StoreLetExpr initializer
                    if var.kind == SemanticVariableKind::Identifier {
                        if let IrExpression::StoreLet(_) = var.initializer.as_ref() {
                            names.push(var.name.clone());
                        }
                    }
                }
            }
            names
        };

        if let_names.is_empty() {
            continue;
        }

        // Second pass: for each let name, walk through all ops and replace
        // LexicalRead with matching name that appears before the Variable op
        let allocator = job.allocator;
        let view = match job.view_mut(view_xref) {
            Some(v) => v,
            None => continue,
        };

        // We process by iterating and tracking which let names have been "declared".
        // A let name is "declared" AFTER we finish transforming its Variable op.
        // This matches Angular which walks backward from the declaration op itself,
        // replacing self-references (e.g. `@let x = x + 1`) as well.
        let mut declared_names: Vec<Ident<'_>> = Vec::new();

        for op in view.update.iter_mut() {
            // Check if this op declares a let variable — extract the name before
            // transforming so we can mark it as declared AFTER the transform.
            let newly_declared = if let UpdateOp::Variable(var) = &*op {
                if var.kind == SemanticVariableKind::Identifier {
                    if let IrExpression::StoreLet(_) = var.initializer.as_ref() {
                        Some(var.name.clone())
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            };

            // Replace any LexicalRead with undeclared let names.
            // This runs BEFORE marking the current op's name as declared, so
            // self-references in the declaration op are also replaced.
            let let_names_ref = &let_names;
            let declared_ref = &declared_names;

            transform_expressions_in_update_op(
                op,
                &|expr, _flags| {
                    if let IrExpression::LexicalRead(lr) = expr {
                        // Check if this is a let name that hasn't been declared yet
                        if let_names_ref.contains(&lr.name) && !declared_ref.contains(&lr.name) {
                            *expr = if supports_invalid_instruction {
                                create_invalid_expr(allocator, core_namespace)
                            } else {
                                undefined_expr(allocator)
                            };
                        }
                    }
                },
                VisitorContextFlag::NONE,
            );

            // Mark this name as declared AFTER transforming, so subsequent ops
            // can legally reference it, but the declaration op itself cannot.
            if let Some(name) = newly_declared {
                declared_names.push(name);
            }
        }
    }
}

/// The literal `undefined`.
fn undefined_expr(allocator: &Allocator) -> IrExpression<'_> {
    IrExpression::Ast(Box::new_in(
        AngularExpression::LiteralPrimitive(Box::new_in(
            LiteralPrimitive {
                span: ParseSpan::new(0, 0),
                source_span: AbsoluteSourceSpan::new(0, 0),
                value: LiteralValue::Undefined,
            },
            &allocator,
        )),
        &allocator,
    ))
}
