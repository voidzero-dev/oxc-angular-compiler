//! Template ingestion: R3 AST → IR operations.
//!
//! This module transforms the R3 AST representation into IR operations
//! that can be processed by the compilation phases.
//!
//! ## Expression Handling
//!
//! Expressions from R3 nodes are stored in the `ExpressionStore` and referenced
//! via `ExpressionId` using the Reference + Index pattern. This avoids cloning
//! expressions and maintains proper ownership.
//!
//! The R3 nodes are consumed (moved) during ingestion, which allows us to take
//! ownership of the expressions and store them properly without cloning.
//!
//! Ported from Angular's `template/pipeline/src/ingest.ts`.

use oxc_allocator::{Allocator, Box, Vec};
use oxc_diagnostics::OxcDiagnostic;
use oxc_span::Span;
use oxc_str::Ident;

use super::compilation::{
    CTX_REF, ComponentCompilationJob, DeferBlockDepsEmitMode, DeferMetadata,
    HostBindingCompilationJob, I18nMessageMetadata, TemplateCompilationMode,
};
use super::conversion::prefix_with_namespace;
use super::phases::{create_placeholder_expression, is_control_eligible};
use crate::ast::expression::{
    AbsoluteSourceSpan, AngularExpression, ParseSpan, ParsedEventType, ThisReceiver,
};
use crate::ast::r3::{
    I18nIcuPlaceholder, I18nMessage, I18nMeta, I18nNode, R3BoundAttribute, R3BoundEvent,
    R3BoundText, R3BoundaryBlock, R3Content, R3DeferredBlock, R3Element, R3ForLoopBlock, R3Icu,
    R3IcuPlaceholder, R3IfBlock, R3LetDeclaration, R3Node, R3SwitchBlock, R3Template,
    R3TemplateAttr, R3Text, R3TextAttribute, SecurityContext,
};
use crate::ir::enums::{
    AnimationKind, BindingKind, DeferOpModifierKind, DeferTriggerKind, Namespace,
    TDeferDetailsFlags, TemplateKind,
};
use crate::ir::expression::{
    BinaryExpr, ConditionalCaseExpr, ContextExpr, EmptyExpr, IrBinaryOperator, IrExpression,
    LexicalReadExpr, PipeBindingExpr, ResolvedCallExpr, ResolvedKeyedReadExpr,
    ResolvedPropertyReadExpr, SafeInvokeFunctionExpr, SafeKeyedReadExpr, SafePropertyReadExpr,
    SlotHandle, TwoWayBindingSetExpr, VisitorContextFlag, transform_expressions_in_expression,
};
use crate::ir::ops::{
    AnimationListenerOp, BindingOp, BoundaryCreateOp, BoundaryErrorCreateOp, BoundaryUpdateOp,
    ConditionalBranchCreateOp, ConditionalOp, ConditionalUpdateOp, ControlArguments, ControlOp,
    CreateOp, CreateOpBase, DeclareLetOp, DeferOnOp, DeferOp, DeferWhenOp, ElementEndOp,
    ElementStartOp, ExtractedAttributeOp, I18nAttributesOp, I18nEndOp, I18nPlaceholder,
    I18nSlotHandle, I18nStartOp, IcuEndOp, IcuStartOp, InterpolateTextOp, ListenerOp, LocalRef,
    ProjectionOp, RepeaterCreateOp, RepeaterOp, RepeaterVarNames, SlotId, StatementOp, StoreLetOp,
    TemplateOp, TextOp, TwoWayListenerOp, UpdateOp, UpdateOpBase, XrefId,
};
use crate::output::ast::{OutputExpression, ReadVarExpr};
use crate::pipeline::compilation::{AliasVariable, ContextVariable};
use indexmap::IndexMap;
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};
use std::cell::RefCell;

/// Options for ingesting a component template.
///
/// These options mirror the parameters passed to Angular's `ingestComponent()` function
/// in `template/pipeline/src/ingest.ts`.
///
/// Ported from Angular's ingestComponent parameters (lines 57-68 in ingest.ts).
#[derive(Debug)]
pub struct IngestOptions<'a> {
    /// Template compilation mode (Full or DomOnly).
    ///
    /// Use `DomOnly` when the component is standalone and has no directive dependencies.
    pub mode: TemplateCompilationMode,

    /// Relative path to the context file for i18n suffix generation.
    ///
    /// Used to generate unique, file-based variable names for i18n translations.
    pub relative_context_file_path: Option<Ident<'a>>,

    /// Whether to use external message IDs in i18n variable names.
    ///
    /// When true, generates variable names like `MSG_EXTERNAL_abc123$$SUFFIX`.
    /// When false, uses file-based naming like `MSG_SUFFIX_0`.
    pub i18n_use_external_ids: bool,

    /// Defer block emit mode (PerBlock or PerComponent).
    ///
    /// PerBlock is used in full compilation mode when the compiler has information
    /// about which dependencies belong to which defer block.
    /// PerComponent is used in local/JIT compilation.
    pub defer_block_deps_emit_mode: DeferBlockDepsEmitMode,

    /// The template's path relative to the project root, for source locations.
    pub relative_template_path: Option<Ident<'a>>,

    /// Whether to enable debug source locations (Angular's `enableTemplateSourceLocations`).
    ///
    /// When enabled, the compiler generates `ɵɵattachSourceLocations` calls for debugging.
    pub enable_debug_locations: bool,

    /// The text the template's element positions count in.
    ///
    /// Required when `enable_debug_locations` is true.
    pub template_source:
        Option<crate::pipeline::phases::attach_source_locations::TemplateSource<'a>>,

    /// The template, when a source map is wanted.
    pub mapped_template: Option<&'a str>,

    /// Reference to the deferrable dependencies function for PerComponent mode.
    ///
    /// This corresponds to Angular's `allDeferrableDepsFn` parameter.
    /// When using `DeferBlockDepsEmitMode::PerComponent`, this function provides
    /// all deferrable dependencies for the entire component.
    ///
    /// Ported from Angular's ingestComponent parameter (line 65 in ingest.ts).
    pub all_deferrable_deps_fn: Option<OutputExpression<'a>>,

    /// Dependency function of each `@defer` block, keyed by the block's source
    /// span. Only read in `PerBlock` mode.
    pub defer_blocks: FxHashMap<oxc_span::Span, Option<OutputExpression<'a>>>,

    /// Starting index for the constant pool's name counter.
    ///
    /// This is used when compiling multiple components in the same file to ensure
    /// constant names don't conflict. Each component continues from where the
    /// previous component's pool left off.
    ///
    /// For example, if component 1 uses _c0, _c1, _c2, then component 2 should
    /// be created with `pool_starting_index: 3` to start with _c3.
    ///
    /// Default is 0 (start from _c0).
    pub pool_starting_index: u32,

    /// Angular version for feature-gated instruction selection.
    ///
    /// When set to a version < 20, the compiler emits `ɵɵtemplate` instead of
    /// `ɵɵconditionalCreate`/`ɵɵconditionalBranchCreate` for `@if`/`@switch` blocks.
    /// When `None`, assumes latest Angular version (v20+ behavior).
    pub angular_version: Option<crate::AngularVersion>,

    /// Explicit override for the `legacyOptionalChaining` compiler option.
    ///
    /// When `None`, the safe-navigation default is derived from `angular_version`
    /// (legacy `null` for < v22, native optional chaining for >= v22, legacy when
    /// the version is unknown).
    pub legacy_optional_chaining: Option<bool>,
}

impl Default for IngestOptions<'_> {
    fn default() -> Self {
        Self {
            mode: TemplateCompilationMode::Full,
            relative_context_file_path: None,
            i18n_use_external_ids: true,
            defer_block_deps_emit_mode: DeferBlockDepsEmitMode::PerBlock,
            relative_template_path: None,
            enable_debug_locations: false,
            template_source: None,
            mapped_template: None,
            all_deferrable_deps_fn: None,
            defer_blocks: FxHashMap::default(),
            pool_starting_index: 0,
            angular_version: None,
            legacy_optional_chaining: None,
        }
    }
}

/// Stores an expression from an R3 node and returns an IrExpression that references it.
///
/// This is the preferred way to handle expressions during ingestion. The expression
/// is stored in the CompilationJob's ExpressionStore and referenced by ID.
fn store_and_ref_expr<'a>(
    job: &mut ComponentCompilationJob<'a>,
    expr: AngularExpression<'a>,
) -> Box<'a, IrExpression<'a>> {
    let id = job.store_expression(expr);
    Box::new_in(IrExpression::ExpressionRef(id), &job.allocator)
}

/// Whether the parser of this version returned the inner expression of `(a)`. Parentheses
/// then do not end a safe access: `(a?.b).c` is `null` for a nullish `a`.
fn drops_parens(version: Option<crate::AngularVersion>) -> bool {
    version.is_some_and(|v| !v.keeps_parenthesized_expressions())
}

/// The target of an assignment. Before v20.1.0-next.0 `name = value` was a `PropertyWrite`,
/// which always wrote to the component: `this.name = value`.
fn assignment_target<'a>(
    allocator: &'a Allocator,
    version: Option<crate::AngularVersion>,
    target: AngularExpression<'a>,
) -> AngularExpression<'a> {
    if version.is_none_or(|v| v.resolves_assigned_names()) {
        return target;
    }
    let AngularExpression::PropertyRead(mut read) = target else { return target };
    if let AngularExpression::ImplicitReceiver(receiver) = &read.receiver {
        let this = ThisReceiver { span: receiver.span, source_span: receiver.source_span };
        read.receiver = AngularExpression::ThisReceiver(Box::new_in(this, &allocator));
    }
    AngularExpression::PropertyRead(read)
}

/// Where a part of an expression is, for the source map. `span` is relative to the start of the
/// expression, which `base` is the span of. Without a `base`, the expression is not mapped.
///
/// Ported from Angular's `convertSourceSpan` in `ingest.ts`.
fn convert_source_span(span: ParseSpan, base: Option<Span>) -> Option<Span> {
    base.map(|base| Span::new(base.start + span.start, base.start + span.end))
}

/// The span of an expression in the `ExpressionStore`, where only the source map reads it.
fn mapped_source_span(span: Option<Span>) -> AbsoluteSourceSpan {
    span.map_or(AbsoluteSourceSpan::UNMAPPED, |span| AbsoluteSourceSpan::new(span.start, span.end))
}

/// Converts an Angular expression to an IR expression during ingestion.
///
/// This function directly converts pipe expressions to their IR equivalents,
/// making them visible to subsequent phases like `pipe_creation`.
/// Safe navigation expressions are stored in the ExpressionStore to be processed
/// by the `expand_safe_reads` phase later.
/// Other expressions are stored in the ExpressionStore and referenced by ID.
///
/// `base` is where the expression is (see [`convert_source_span`]).
///
/// This matches Angular's TypeScript `convertAst` function in `ingest.ts`.
fn convert_ast_to_ir<'a>(
    job: &mut ComponentCompilationJob<'a>,
    expr: AngularExpression<'a>,
    base: Option<Span>,
) -> Box<'a, IrExpression<'a>> {
    let allocator = job.allocator;

    match expr {
        // Convert BindingPipe to IrExpression::PipeBinding
        // This makes pipes visible to the pipe_creation phase
        AngularExpression::BindingPipe(pipe) => {
            let pipe = pipe.unbox();
            let target = job.allocate_xref_id();

            // Convert the pipe input and arguments to IR expressions
            let mut args = Vec::with_capacity_in(1 + pipe.args.len(), &allocator);

            // First argument is the pipe input expression
            let input_expr = convert_ast_to_ir(job, pipe.exp, base);
            args.push(input_expr.unbox());

            // Remaining arguments are the pipe arguments
            for arg in pipe.args {
                let arg_expr = convert_ast_to_ir(job, arg, base);
                args.push(arg_expr.unbox());
            }

            Box::new_in(
                IrExpression::PipeBinding(Box::new_in(
                    PipeBindingExpr {
                        target,
                        target_slot: SlotHandle::new(),
                        name: pipe.name,
                        args,
                        var_offset: None,
                        source_span: Some(pipe.source_span.to_span()),
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Non-null assertion is transparent - just unwrap and convert inner expression
        AngularExpression::NonNullAssert(nna) => {
            let nna = nna.unbox();
            convert_ast_to_ir(job, nna.expression, base)
        }

        // Convert SafePropertyRead (a?.b) to IR SafePropertyReadExpr
        // This makes safe reads visible to the expand_safe_reads phase
        AngularExpression::SafePropertyRead(safe) => {
            let safe = safe.unbox();
            let receiver = convert_ast_to_ir(job, safe.receiver, base);
            Box::new_in(
                IrExpression::SafePropertyRead(Box::new_in(
                    SafePropertyReadExpr {
                        receiver,
                        name: safe.name,
                        source_span: Some(safe.source_span.to_span()),
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert SafeKeyedRead (a?.[b]) to IR SafeKeyedReadExpr
        AngularExpression::SafeKeyedRead(safe) => {
            let safe = safe.unbox();
            let receiver = convert_ast_to_ir(job, safe.receiver, base);
            let index = convert_ast_to_ir(job, safe.key, base);
            Box::new_in(
                IrExpression::SafeKeyedRead(Box::new_in(
                    SafeKeyedReadExpr {
                        receiver,
                        index,
                        source_span: Some(safe.source_span.to_span()),
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert SafeCall (a?.()) to IR SafeInvokeFunctionExpr
        AngularExpression::SafeCall(safe) => {
            let safe = safe.unbox();
            let receiver = convert_ast_to_ir(job, safe.receiver, base);
            let mut args = Vec::with_capacity_in(safe.args.len(), &allocator);
            for arg in safe.args {
                let arg_expr = convert_ast_to_ir(job, arg, base);
                args.push(arg_expr.unbox());
            }
            Box::new_in(
                IrExpression::SafeInvokeFunction(Box::new_in(
                    SafeInvokeFunctionExpr {
                        receiver,
                        args,
                        source_span: convert_source_span(safe.span, base),
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert LiteralArray - recursively convert elements to preserve pipes.
        // Spread elements (e.g. [...base, item]) are preserved via the spreads parallel vec.
        AngularExpression::LiteralArray(arr) => {
            let arr = arr.unbox();
            let mut elements = Vec::with_capacity_in(arr.expressions.len(), &allocator);
            let mut spreads = Vec::with_capacity_in(arr.expressions.len(), &allocator);
            for elem in arr.expressions {
                let is_spread = matches!(elem, AngularExpression::SpreadElement(_));
                let inner = if let AngularExpression::SpreadElement(s) = elem {
                    convert_ast_to_ir(job, s.unbox().expression, base)
                } else {
                    convert_ast_to_ir(job, elem, base)
                };
                elements.push(inner.unbox());
                spreads.push(is_spread);
            }
            Box::new_in(
                IrExpression::LiteralArray(Box::new_in(
                    crate::ir::expression::IrLiteralArrayExpr {
                        elements,
                        spreads,
                        source_span: None,
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert LiteralMap (object literal) - recursively convert values to preserve pipes.
        // Spread entries (e.g. { ...base, key: val }) are preserved: spread keys get a dummy
        // empty Ident with spreads[i] = true so later phases can emit them correctly.
        AngularExpression::LiteralMap(map) => {
            use crate::ast::expression::LiteralMapKey;
            let map = map.unbox();
            let mut keys = Vec::with_capacity_in(map.keys.len(), &allocator);
            let mut values = Vec::with_capacity_in(map.values.len(), &allocator);
            let mut quoted = Vec::with_capacity_in(map.keys.len(), &allocator);
            let mut spreads = Vec::with_capacity_in(map.keys.len(), &allocator);

            for (key, value) in map.keys.into_iter().zip(map.values.into_iter()) {
                match key {
                    LiteralMapKey::Property(prop) => {
                        keys.push(prop.key);
                        quoted.push(prop.quoted);
                        spreads.push(false);
                    }
                    LiteralMapKey::Spread(_) => {
                        keys.push(Ident::from(""));
                        quoted.push(false);
                        spreads.push(true);
                    }
                }
                let value_expr = convert_ast_to_ir(job, value, base);
                values.push(value_expr.unbox());
            }

            Box::new_in(
                IrExpression::LiteralMap(Box::new_in(
                    crate::ir::expression::IrLiteralMapExpr {
                        keys,
                        values,
                        quoted,
                        spreads,
                        source_span: convert_source_span(map.span, base),
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert Binary expression - recursively convert operands to preserve pipes
        // This is needed for expressions like `a ?? (b | pipe)` where the pipe is nested
        AngularExpression::Binary(bin) => {
            let bin = bin.unbox();
            let left = if bin.operation == crate::ast::expression::BinaryOperator::Assign {
                assignment_target(allocator, job.angular_version, bin.left)
            } else {
                bin.left
            };
            let lhs = convert_ast_to_ir(job, left, base);
            let rhs = convert_ast_to_ir(job, bin.right, base);

            Box::new_in(
                IrExpression::Binary(oxc_allocator::Box::new_in(
                    crate::ir::expression::BinaryExpr {
                        operator: convert_binary_op(bin.operation),
                        lhs,
                        rhs,
                        source_span: Some(bin.source_span.to_span()),
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert ParenthesizedExpression - recursively convert inner expression to preserve pipes
        // This is needed for expressions like `(a | pipe)` where the pipe is inside parens
        AngularExpression::ParenthesizedExpression(paren) => {
            let paren = paren.unbox();
            let inner = convert_ast_to_ir(job, paren.expression, base);
            if drops_parens(job.angular_version) {
                return inner;
            }
            Box::new_in(
                IrExpression::Parenthesized(Box::new_in(
                    crate::ir::expression::IrParenthesizedExpr { expr: inner, source_span: None },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert Conditional expression (ternary) - recursively convert operands to preserve pipes
        AngularExpression::Conditional(cond) => {
            let cond = cond.unbox();
            let condition = convert_ast_to_ir(job, cond.condition, base);
            let true_exp = convert_ast_to_ir(job, cond.true_exp, base);
            let false_exp = convert_ast_to_ir(job, cond.false_exp, base);

            Box::new_in(
                IrExpression::Ternary(oxc_allocator::Box::new_in(
                    crate::ir::expression::TernaryExpr {
                        condition,
                        true_expr: true_exp,
                        false_expr: false_exp,
                        source_span: Some(cond.source_span.to_span()),
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert PropertyRead - recursively convert receiver to preserve pipes
        // This handles expressions like `(root$ | async).nav` where the pipe is in the receiver
        // Matches Angular's convertAst for PropertyRead in ingest.ts
        AngularExpression::PropertyRead(prop) => {
            let prop = prop.unbox();

            // Check if this is a simple property read from implicit receiver (just a name)
            if matches!(prop.receiver, AngularExpression::ImplicitReceiver(_))
                && !matches!(prop.receiver, AngularExpression::ThisReceiver(_))
            {
                // This is like `foo` which becomes LexicalRead
                Box::new_in(
                    IrExpression::LexicalRead(oxc_allocator::Box::new_in(
                        LexicalReadExpr {
                            name: prop.name,
                            source_span: Some(prop.source_span.to_span()),
                        },
                        &allocator,
                    )),
                    &allocator,
                )
            } else if matches!(prop.receiver, AngularExpression::ThisReceiver(_)) {
                // Explicit `this` property read (e.g., `this.formGroup`) becomes a
                // ResolvedPropertyRead with Context receiver. This is critical for embedded
                // views because the resolve phases need to see the ContextExpr(root_xref)
                // to properly generate nextContext() calls.
                Box::new_in(
                    IrExpression::ResolvedPropertyRead(oxc_allocator::Box::new_in(
                        ResolvedPropertyReadExpr {
                            receiver: Box::new_in(
                                IrExpression::Context(oxc_allocator::Box::new_in(
                                    crate::ir::expression::ContextExpr {
                                        view: job.root.xref,
                                        source_span: Some(prop.source_span.to_span()),
                                    },
                                    &allocator,
                                )),
                                &allocator,
                            ),
                            name: prop.name,
                            optional: false,
                            source_span: Some(prop.source_span.to_span()),
                        },
                        &allocator,
                    )),
                    &allocator,
                )
            } else {
                // This is a nested property read like `(expr).name`
                // Recursively convert the receiver to preserve any pipes
                let receiver = convert_ast_to_ir(job, prop.receiver, base);
                Box::new_in(
                    IrExpression::ResolvedPropertyRead(oxc_allocator::Box::new_in(
                        ResolvedPropertyReadExpr {
                            receiver,
                            name: prop.name,
                            optional: false,
                            source_span: Some(prop.source_span.to_span()),
                        },
                        &allocator,
                    )),
                    &allocator,
                )
            }
        }

        // Convert KeyedRead - recursively convert receiver and key to preserve pipes
        // This handles expressions like `(items$ | async)[0]` where the pipe is in the receiver
        AngularExpression::KeyedRead(keyed) => {
            let keyed = keyed.unbox();
            let receiver = convert_ast_to_ir(job, keyed.receiver, base);
            let key = convert_ast_to_ir(job, keyed.key, base);
            Box::new_in(
                IrExpression::ResolvedKeyedRead(oxc_allocator::Box::new_in(
                    ResolvedKeyedReadExpr {
                        receiver,
                        key,
                        optional: false,
                        source_span: Some(keyed.source_span.to_span()),
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert Call - recursively convert receiver and args to preserve pipes
        // This handles expressions like `(fn$ | async)(arg | pipe)` where pipes are in receiver or args
        AngularExpression::Call(call) => {
            let call = call.unbox();
            let receiver = convert_ast_to_ir(job, call.receiver, base);
            let mut args = Vec::with_capacity_in(call.args.len(), &allocator);
            for arg in call.args {
                let arg_expr = convert_ast_to_ir(job, arg, base);
                args.push(arg_expr.unbox());
            }
            Box::new_in(
                IrExpression::ResolvedCall(oxc_allocator::Box::new_in(
                    ResolvedCallExpr {
                        receiver,
                        args,
                        optional: false,
                        source_span: convert_source_span(call.span, base),
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert PrefixNot (!) - recursively convert operand to preserve pipes
        // This handles expressions like `!(value$ | async)` where the pipe is in the operand
        AngularExpression::PrefixNot(not) => {
            let not = not.unbox();
            let expr = convert_ast_to_ir(job, not.expression, base);
            Box::new_in(
                IrExpression::Not(oxc_allocator::Box::new_in(
                    crate::ir::expression::NotExpr {
                        expr,
                        source_span: Some(not.source_span.to_span()),
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert Unary (+/-) - recursively convert operand to preserve pipes
        // This handles expressions like `+(value$ | pipe)` where the pipe is in the operand
        AngularExpression::Unary(unary) => {
            let unary = unary.unbox();
            let expr = convert_ast_to_ir(job, unary.expr, base);
            let operator = match unary.operator {
                crate::ast::expression::UnaryOperator::Plus => {
                    crate::ir::expression::IrUnaryOperator::Plus
                }
                crate::ast::expression::UnaryOperator::Minus => {
                    crate::ir::expression::IrUnaryOperator::Minus
                }
                crate::ast::expression::UnaryOperator::Increment => {
                    crate::ir::expression::IrUnaryOperator::Increment
                }
                crate::ast::expression::UnaryOperator::Decrement => {
                    crate::ir::expression::IrUnaryOperator::Decrement
                }
            };
            Box::new_in(
                IrExpression::Unary(oxc_allocator::Box::new_in(
                    crate::ir::expression::UnaryExpr {
                        operator,
                        expr,
                        source_span: Some(unary.source_span.to_span()),
                        is_prefix: unary.is_prefix,
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert TypeofExpression - recursively convert operand to preserve pipes
        AngularExpression::TypeofExpression(typeof_expr) => {
            let typeof_expr = typeof_expr.unbox();
            let expr = convert_ast_to_ir(job, typeof_expr.expression, base);
            Box::new_in(
                IrExpression::Typeof(oxc_allocator::Box::new_in(
                    crate::ir::expression::TypeofExpr {
                        expr,
                        source_span: Some(typeof_expr.source_span.to_span()),
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert VoidExpression - recursively convert operand to preserve pipes
        AngularExpression::VoidExpression(void_expr) => {
            let void_expr = void_expr.unbox();
            let expr = convert_ast_to_ir(job, void_expr.expression, base);
            Box::new_in(
                IrExpression::Void(oxc_allocator::Box::new_in(
                    crate::ir::expression::VoidExpr {
                        expr,
                        source_span: Some(void_expr.source_span.to_span()),
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Empty expression - convert directly to IrExpression::Empty
        // This ensures is_empty() check works in remove_empty_bindings phase
        // TypeScript reference: ingest.ts lines 1184-1185
        AngularExpression::Empty(empty) => {
            let empty = empty.unbox();
            Box::new_in(
                IrExpression::Empty(Box::new_in(
                    EmptyExpr { source_span: Some(empty.source_span.to_span()) },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert TemplateLiteral - recursively convert inner expressions to preserve pipes.
        // Without this, template literals fall through to store_and_ref_expr, which stores
        // the entire literal as a raw AST blob. Any BindingPipe inside is then invisible to
        // the pipe_creation phase and any @let variable reads inside are never resolved.
        AngularExpression::TemplateLiteral(tl) => {
            let tl = tl.unbox();
            let mut elements = Vec::with_capacity_in(tl.elements.len(), &allocator);
            for elem in tl.elements.iter() {
                elements.push(crate::ir::expression::IrTemplateLiteralElement {
                    text: elem.text.clone(),
                    source_span: convert_source_span(elem.span, base),
                });
            }
            let mut expressions = Vec::with_capacity_in(tl.expressions.len(), &allocator);
            for expr in tl.expressions {
                let converted = convert_ast_to_ir(job, expr, base);
                expressions.push(converted.unbox());
            }
            Box::new_in(
                IrExpression::ResolvedTemplateLiteral(Box::new_in(
                    crate::ir::expression::ResolvedTemplateLiteralExpr {
                        elements,
                        expressions,
                        tagged: false,
                        source_span: convert_source_span(tl.span, base),
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert TaggedTemplateLiteral the same way, with the tag as the first expression.
        AngularExpression::TaggedTemplateLiteral(tagged) => {
            let tagged = tagged.unbox();
            let source_span = convert_source_span(tagged.span, base);
            let tl = tagged.template;
            let mut elements = Vec::with_capacity_in(tl.elements.len(), &allocator);
            for elem in &tl.elements {
                elements.push(crate::ir::expression::IrTemplateLiteralElement {
                    text: elem.text,
                    source_span: convert_source_span(elem.span, base),
                });
            }
            let mut expressions = Vec::with_capacity_in(tl.expressions.len() + 1, &allocator);
            expressions.push(convert_ast_to_ir(job, tagged.tag, base).unbox());
            for expr in tl.expressions {
                expressions.push(convert_ast_to_ir(job, expr, base).unbox());
            }
            Box::new_in(
                IrExpression::ResolvedTemplateLiteral(Box::new_in(
                    crate::ir::expression::ResolvedTemplateLiteralExpr {
                        elements,
                        expressions,
                        tagged: true,
                        source_span,
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert SpreadElement (a call argument such as `fn(...args)`) - recursively convert
        // the operand so the names it reads are resolved, and keep the spread.
        AngularExpression::SpreadElement(spread) => {
            let spread = spread.unbox();
            let source_span = None;
            let expr = convert_ast_to_ir(job, spread.expression, base);
            Box::new_in(
                IrExpression::Unary(oxc_allocator::Box::new_in(
                    crate::ir::expression::UnaryExpr {
                        operator: crate::ir::expression::IrUnaryOperator::Spread,
                        expr,
                        source_span,
                        is_prefix: true,
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert ArrowFunction - recursively convert the body so the names it reads are
        // resolved, then keep reads of the arrow's own parameters as plain variables.
        AngularExpression::ArrowFunction(arrow) => {
            let arrow = arrow.unbox();
            let source_span = Some(arrow.source_span.to_span());
            let mut params = Vec::with_capacity_in(arrow.parameters.len(), &allocator);
            for param in &arrow.parameters {
                params.push(crate::output::ast::FnParam { name: param.name });
            }
            let body = convert_ast_to_ir(job, arrow.body, base);
            let mut expr = IrExpression::ArrowFunction(Box::new_in(
                crate::ir::expression::ArrowFunctionExpr {
                    params,
                    body,
                    ops: Vec::new_in(&allocator),
                    var_offset: None,
                    hoisted: false,
                    source_span,
                },
                &allocator,
            ));
            update_parameter_references(&mut expr, allocator);
            Box::new_in(expr, &allocator)
        }

        AngularExpression::LiteralPrimitive(mut literal) => {
            literal.source_span = mapped_source_span(convert_source_span(literal.span, base));
            store_and_ref_expr(job, AngularExpression::LiteralPrimitive(literal))
        }
        // Angular maps a regular expression to all of the expression it is in.
        AngularExpression::RegularExpressionLiteral(mut regex) => {
            regex.source_span = mapped_source_span(base);
            store_and_ref_expr(job, AngularExpression::RegularExpressionLiteral(regex))
        }

        // For all other expressions, store in ExpressionStore and return reference.
        other => store_and_ref_expr(job, other),
    }
}

/// Replaces reads of an arrow function's parameters with plain variable reads, so the
/// name resolution phases leave them alone instead of resolving them against template
/// variables or the component context.
///
/// Like Angular, the parameter set only grows: parameters of a nested arrow are added
/// when that arrow is visited (after its body), and are not removed afterwards.
///
/// Ported from Angular's `updateParameterReferences` in `ingest.ts`.
fn update_parameter_references<'a>(root: &mut IrExpression<'a>, allocator: &'a Allocator) {
    let parameter_names: RefCell<FxHashSet<Ident<'a>>> = RefCell::new(FxHashSet::default());
    if let IrExpression::ArrowFunction(arrow) = &*root {
        parameter_names.borrow_mut().extend(arrow.params.iter().map(|p| p.name));
    }
    transform_expressions_in_expression(
        root,
        &|expr, _flags| match expr {
            IrExpression::ArrowFunction(arrow) => {
                parameter_names.borrow_mut().extend(arrow.params.iter().map(|p| p.name));
            }
            IrExpression::LexicalRead(read) if parameter_names.borrow().contains(&read.name) => {
                *expr = IrExpression::OutputExpr(Box::new_in(
                    OutputExpression::ReadVar(Box::new_in(
                        ReadVarExpr { name: read.name, source_span: None },
                        &allocator,
                    )),
                    &allocator,
                ));
            }
            _ => {}
        },
        VisitorContextFlag::NONE,
    );
}

/// Converts an AST binary operator to an IR binary operator.
fn convert_binary_op(
    op: crate::ast::expression::BinaryOperator,
) -> crate::ir::expression::IrBinaryOperator {
    use crate::ast::expression::BinaryOperator as AstOp;
    use crate::ir::expression::IrBinaryOperator as IrOp;

    match op {
        AstOp::Add => IrOp::Plus,
        AstOp::Subtract => IrOp::Minus,
        AstOp::Multiply => IrOp::Multiply,
        AstOp::Divide => IrOp::Divide,
        AstOp::Modulo => IrOp::Modulo,
        AstOp::Power => IrOp::Exponentiation,
        AstOp::Equal => IrOp::Equals,
        AstOp::NotEqual => IrOp::NotEquals,
        AstOp::StrictEqual => IrOp::Identical,
        AstOp::StrictNotEqual => IrOp::NotIdentical,
        AstOp::LessThan => IrOp::Lower,
        AstOp::LessThanOrEqual => IrOp::LowerEquals,
        AstOp::GreaterThan => IrOp::Bigger,
        AstOp::GreaterThanOrEqual => IrOp::BiggerEquals,
        AstOp::And => IrOp::And,
        AstOp::Or => IrOp::Or,
        AstOp::NullishCoalescing => IrOp::NullishCoalesce,
        AstOp::In => IrOp::In,
        AstOp::Instanceof => IrOp::Instanceof,
        AstOp::Assign => IrOp::Assign,
        AstOp::AddAssign => IrOp::AdditionAssignment,
        AstOp::SubtractAssign => IrOp::SubtractionAssignment,
        AstOp::MultiplyAssign => IrOp::MultiplicationAssignment,
        AstOp::DivideAssign => IrOp::DivisionAssignment,
        AstOp::ModuloAssign => IrOp::RemainderAssignment,
        AstOp::PowerAssign => IrOp::ExponentiationAssignment,
        AstOp::AndAssign => IrOp::AndAssignment,
        AstOp::OrAssign => IrOp::OrAssignment,
        AstOp::NullishCoalescingAssign => IrOp::NullishCoalesceAssignment,
    }
}

/// Converts an Angular expression to IR, handling interpolations with i18n placeholders.
///
/// This is used for bound text inside i18n blocks where the i18n metadata contains
/// placeholder names that need to be preserved for the i18n message generation.
///
/// Ported from Angular's ingestBoundText (ingest.ts lines 506-512) which passes
/// i18nPlaceholders to the Interpolation constructor.
fn convert_interpolation_to_ir_with_i18n_placeholders<'a>(
    job: &mut ComponentCompilationJob<'a>,
    expr: AngularExpression<'a>,
    i18n_placeholders: Vec<'a, Ident<'a>>,
    source_span: Span,
) -> Box<'a, IrExpression<'a>> {
    let allocator = job.allocator;

    // If it's an interpolation, convert to IR interpolation with inner expressions
    if let AngularExpression::Interpolation(interp_box) = expr {
        // Unbox the interpolation to take ownership of its fields
        let interp = interp_box.unbox();

        let mut ir_expressions = Vec::new_in(&allocator);
        for inner_expr in interp.expressions {
            // Convert each inner expression to IR (handles pipes, safe nav, etc.)
            let converted = convert_ast_to_ir(job, inner_expr, None);
            ir_expressions.push(converted.unbox());
        }

        Box::new_in(
            IrExpression::Interpolation(Box::new_in(
                crate::ir::expression::Interpolation {
                    strings: interp.strings,
                    expressions: ir_expressions,
                    i18n_placeholders,
                    source_span: Some(source_span),
                },
                &allocator,
            )),
            &allocator,
        )
    } else {
        // For non-interpolation expressions, convert to IR
        convert_ast_to_ir(job, expr, None)
    }
}
/// Ingests a component template into a compilation job.
///
/// This function consumes the R3 AST nodes, moving expressions into the IR.
/// The R3 nodes cannot be used after ingestion.
///
/// This is a convenience wrapper around `ingest_component_with_options` that uses
/// default options. For full control over compilation settings, use
/// `ingest_component_with_options` directly.
pub fn ingest_component<'a>(
    allocator: &'a Allocator,
    component_name: Ident<'a>,
    template: Vec<'a, R3Node<'a>>,
) -> ComponentCompilationJob<'a> {
    ingest_component_with_options(allocator, component_name, template, IngestOptions::default())
}

/// Ingests a component template into a compilation job with the given options.
///
/// This is the full-featured version of `ingest_component` that accepts all
/// compilation options, matching Angular's `ingestComponent()` function signature.
///
/// Ported from Angular's `ingestComponent()` in `template/pipeline/src/ingest.ts`.
///
/// # Parameters
///
/// - `allocator`: The allocator for memory allocation
/// - `component_name`: Name of the component being compiled
/// - `template`: The R3 AST nodes representing the template
/// - `options`: Compilation options including mode, i18n settings, and debug options
///
/// # Returns
///
/// A `ComponentCompilationJob` ready for transformation phases.
pub fn ingest_component_with_options<'a>(
    allocator: &'a Allocator,
    component_name: Ident<'a>,
    template: Vec<'a, R3Node<'a>>,
    options: IngestOptions<'a>,
) -> ComponentCompilationJob<'a> {
    // Create the job with the specified pool starting index.
    // This ensures that when compiling multiple components in the same file,
    // each component's constants have unique names.
    let mut job = ComponentCompilationJob::with_pool_starting_index(
        &allocator,
        component_name,
        options.pool_starting_index,
    );

    // Apply options to the job
    job.mode = options.mode;
    job.relative_context_file_path = options.relative_context_file_path;
    job.i18n_use_external_ids = options.i18n_use_external_ids;
    job.enable_debug_locations = options.enable_debug_locations;
    job.relative_template_path = options.relative_template_path;
    job.template_source = options.template_source;
    job.mapped_template = options.mapped_template;

    // Set defer metadata based on emit mode
    // The all_deferrable_deps_fn is stored on the job and referenced during emit
    job.defer_meta = match options.defer_block_deps_emit_mode {
        DeferBlockDepsEmitMode::PerBlock => {
            DeferMetadata::PerBlock { blocks: options.defer_blocks }
        }
        DeferBlockDepsEmitMode::PerComponent => {
            // In PerComponent mode, dependencies_fn is set from all_deferrable_deps_fn during emit
            DeferMetadata::PerComponent { dependencies_fn: None }
        }
    };

    // Store the all_deferrable_deps_fn reference for emit phase
    // This is used when DeferBlockDepsEmitMode::PerComponent to reference the shared deps function
    job.all_deferrable_deps_fn = options.all_deferrable_deps_fn;

    // Set Angular version for feature-gated instruction selection
    job.angular_version = options.angular_version;
    job.legacy_optional_chaining = options.legacy_optional_chaining;

    let root_xref = job.root.xref;

    for node in template {
        ingest_node(&mut job, root_xref, node);
    }

    job
}

/// Ingests a single R3 node into the appropriate view.
///
/// Consumes the node, taking ownership of expressions.
fn ingest_node<'a>(job: &mut ComponentCompilationJob<'a>, view_xref: XrefId, node: R3Node<'a>) {
    match node {
        R3Node::Text(text) => ingest_text(job, view_xref, text.unbox(), None),
        R3Node::BoundText(bound_text) => {
            ingest_bound_text(job, view_xref, bound_text.unbox(), None)
        }
        R3Node::Element(element) => ingest_element(job, view_xref, element.unbox()),
        R3Node::Template(template) => ingest_template(job, view_xref, template.unbox()),
        R3Node::Content(content) => ingest_content(job, view_xref, content.unbox()),
        R3Node::IfBlock(if_block) => ingest_if_block(job, view_xref, if_block.unbox()),
        R3Node::ForLoopBlock(for_block) => ingest_for_block(job, view_xref, for_block.unbox()),
        R3Node::SwitchBlock(switch_block) => {
            ingest_switch_block(job, view_xref, switch_block.unbox())
        }
        R3Node::DeferredBlock(defer_block) => {
            ingest_defer_block(job, view_xref, defer_block.unbox())
        }
        R3Node::BoundaryBlock(boundary_block) => {
            ingest_boundary_block(job, view_xref, boundary_block.unbox())
        }
        R3Node::LetDeclaration(let_decl) => {
            ingest_let_declaration(job, view_xref, let_decl.unbox())
        }
        R3Node::Comment(_) => {
            // Comments are not ingested into IR
        }
        R3Node::Icu(icu) => ingest_icu(job, view_xref, icu.unbox()),
        R3Node::UnknownBlock(_) => {
            // Unknown blocks are skipped with a warning
        }
        // The following are not standalone nodes in the template
        R3Node::Variable(_) | R3Node::Reference(_) => {
            // Variables and references are handled by their parent nodes
        }
        R3Node::DeferredBlockPlaceholder(_)
        | R3Node::DeferredBlockLoading(_)
        | R3Node::DeferredBlockError(_) => {
            // Defer sub-blocks are handled by the parent defer block
        }
        R3Node::ForLoopBlockEmpty(_) => {
            // Empty block is handled by the parent for block
        }
        R3Node::SwitchBlockCaseGroup(_) => {
            // Switch case groups are handled by the parent switch block
        }
        R3Node::IfBlockBranch(_) => {
            // If branches are handled by the parent if block
        }
        R3Node::BoundaryErrorBlock(_) => {
            // Error blocks are handled by the parent boundary block
        }
        R3Node::ContentBlock(block) => {
            // Only a foreign component can have one.
            job.diagnostics.push(
                OxcDiagnostic::error("Unsupported template node: ContentBlock")
                    .with_label(block.source_span),
            );
        }
        R3Node::Component(component) => {
            // Only a selectorless parse produces these, and the pipeline cannot compile
            // them. Angular's ingest skips them without a word; reporting the node keeps
            // a template from compiling to less than it contains.
            job.diagnostics.push(
                OxcDiagnostic::error(format!(
                    "Selectorless component <{}> cannot be compiled: selectorless components \
                     are not supported.",
                    component.component_name
                ))
                .with_label(component.source_span),
            );
        }
        R3Node::Directive(_) | R3Node::HostElement(_) => {
            // Directives and host elements are resolved during binding/type checking
        }
    }
}

/// Ingests a static text node.
///
/// `icu_placeholder` is provided when this text is part of an ICU expression,
/// indicating the placeholder name for this text within the ICU message.
fn ingest_text<'a>(
    job: &mut ComponentCompilationJob<'a>,
    view_xref: XrefId,
    text: R3Text<'a>,
    icu_placeholder: Option<Ident<'a>>,
) {
    let xref = job.allocate_xref_id();

    let op = CreateOp::Text(TextOp {
        base: CreateOpBase {
            source_span: Some(job.skip_leading_trivia(text.source_span)),
            ..Default::default()
        },
        xref,
        slot: None,
        initial_value: text.value,
        i18n_placeholder: None,
        icu_placeholder,
    });

    if let Some(view) = job.view_mut(view_xref) {
        view.create.push(op);
    }
}

/// Ingests a bound text node (with interpolation).
///
/// `icu_placeholder` is provided when this text is part of an ICU expression,
/// indicating the placeholder name for this text within the ICU message.
fn ingest_bound_text<'a>(
    job: &mut ComponentCompilationJob<'a>,
    view_xref: XrefId,
    bound_text: R3BoundText<'a>,
    icu_placeholder: Option<Ident<'a>>,
) {
    let allocator = job.allocator;
    let xref = job.allocate_xref_id();
    let source_span = Some(job.skip_leading_trivia(bound_text.source_span));

    // Create the text slot
    let text_op = CreateOp::Text(TextOp {
        base: CreateOpBase { source_span, ..Default::default() },
        xref,
        slot: None,
        initial_value: Ident::from(""),
        i18n_placeholder: None,
        icu_placeholder,
    });

    if let Some(view) = job.view_mut(view_xref) {
        view.create.push(text_op);
    }

    // Angular throws here for the text of `<textarea>{{ x }}</textarea>` in an i18n block: the
    // message holds it as a text, not as placeholders.
    if matches!(&bound_text.i18n, Some(I18nMeta::Node(I18nNode::Text(_)))) {
        job.emit_error("Unhandled i18n metadata type for text interpolation: Text");
    }

    // Extract i18n placeholders from the bound text's i18n metadata
    // Ported from Angular's ingestBoundText (ingest.ts lines 485-495)
    let i18n_placeholders: Vec<'_, Ident<'_>> = match &bound_text.i18n {
        Some(I18nMeta::Node(I18nNode::Container(container))) => {
            let mut placeholders = Vec::new_in(&allocator);
            for child in container.children.iter() {
                if let I18nNode::Placeholder(placeholder) = child {
                    placeholders.push(placeholder.name.clone());
                }
            }
            placeholders
        }
        _ => Vec::new_in(&allocator),
    };

    // Convert the interpolation expression to an IR interpolation.
    // This allows inner expressions to be resolved during name resolution.
    let interpolation = convert_interpolation_to_ir_with_i18n_placeholders(
        job,
        bound_text.value,
        i18n_placeholders,
        bound_text.source_span,
    );

    // Create InterpolateText update op
    let update_op = UpdateOp::InterpolateText(InterpolateTextOp {
        base: UpdateOpBase { source_span, ..Default::default() },
        target: xref,
        interpolation,
        i18n_placeholder: None,
    });

    if let Some(view) = job.view_mut(view_xref) {
        view.update.push(update_op);
    }
}

/// Checks if the i18n metadata is a Message containing a single IcuPlaceholder.
/// Returns the ICU placeholder if so, None otherwise.
fn get_single_icu_placeholder<'a, 'b>(
    meta: &'b Option<I18nMeta<'a>>,
) -> Option<&'b I18nIcuPlaceholder<'a>> {
    if let Some(I18nMeta::Message(message)) = meta {
        if message.nodes.len() == 1 {
            if let I18nNode::IcuPlaceholder(icu_placeholder) = &message.nodes[0] {
                return Some(icu_placeholder);
            }
        }
    }
    None
}

/// Records an i18n message's metadata for later phases, keyed by its instance id, and returns
/// that id. Metadata already recorded for the same message is kept.
fn record_i18n_message_metadata<'a>(
    job: &mut ComponentCompilationJob<'a>,
    message: &I18nMessage<'a>,
) -> u32 {
    let allocator = job.allocator;
    job.i18n_message_metadata
        .entry(message.instance_id)
        .or_insert_with(|| I18nMessageMetadata::from_message(allocator, message));
    message.instance_id
}

/// The message of a bound attribute marked with `i18n-*`, if any, recorded for later phases.
///
/// Angular TS stores the i18n.Message object reference directly on the BindingOp without
/// allocating an xref. We store the instance_id as a dedup key instead. The xref for the
/// i18n context is allocated later in create_i18n_contexts.
fn record_binding_i18n_message<'a>(
    job: &mut ComponentCompilationJob<'a>,
    i18n: Option<&I18nMeta<'a>>,
) -> Option<u32> {
    match i18n {
        Some(I18nMeta::Message(message)) => Some(record_i18n_message_metadata(job, message)),
        _ => None,
    }
}

/// Ingests an ICU expression node (plural, select, selectordinal).
///
/// Creates IcuStartOp and IcuEndOp to bracket the ICU expression,
/// and ingests all vars and placeholders within.
///
/// Ported from Angular's `ingestIcu` in `template/pipeline/src/ingest.ts`.
fn ingest_icu<'a>(job: &mut ComponentCompilationJob<'a>, view_xref: XrefId, icu: R3Icu<'a>) {
    // Check if the i18n metadata is a Message with a single IcuPlaceholder
    // TypeScript: if (icu.i18n instanceof i18n.Message && isSingleI18nIcu(icu.i18n))
    let icu_placeholder_name = match get_single_icu_placeholder(&icu.i18n) {
        Some(icu_placeholder) => icu_placeholder.name.clone(),
        None => {
            // TypeScript throws: Error(`Unhandled i18n metadata type for ICU: ${icu.i18n?.constructor.name}`)
            // We report as a diagnostic and return early
            job.diagnostics.push(OxcDiagnostic::error(
                "Unhandled i18n metadata type for ICU: expected Message with single IcuPlaceholder",
            ).with_label(icu.source_span));
            return;
        }
    };

    // The ICU's own message (Angular: `createIcuStartOp(xref, icu.i18n, ...)`). When it is the
    // same message as the enclosing i18n block, the ICU is the message rather than a sub-message.
    let message = match &icu.i18n {
        Some(I18nMeta::Message(message)) => Some(record_i18n_message_metadata(job, message)),
        _ => None,
    };

    let xref = job.allocate_xref_id();

    // Create IcuStartOp
    let start_op = CreateOp::IcuStart(IcuStartOp {
        base: CreateOpBase { source_span: Some(icu.source_span), ..Default::default() },
        xref,
        context: None, // Will be set by create_i18n_contexts phase
        message,
        icu_placeholder: Some(icu_placeholder_name),
    });

    if let Some(view) = job.view_mut(view_xref) {
        view.create.push(start_op);
    }

    // Angular goes through `Object.entries({...icu.vars, ...icu.placeholders})`, which lists the
    // names that are array indexes (`// i18n(ph="1")`) first.
    let mut placeholders = icu.placeholders.into_iter().peekable();
    while let Some((placeholder_name, placeholder)) =
        placeholders.next_if(|(name, _)| crate::i18n::ast::js_array_index(name).is_some())
    {
        ingest_icu_placeholder(job, view_xref, placeholder_name, placeholder);
    }
    for (placeholder_name, bound_text) in icu.vars {
        ingest_bound_text(job, view_xref, bound_text, Some(placeholder_name));
    }
    for (placeholder_name, placeholder) in placeholders {
        ingest_icu_placeholder(job, view_xref, placeholder_name, placeholder);
    }

    // Create IcuEndOp
    let end_op = CreateOp::IcuEnd(IcuEndOp {
        base: CreateOpBase { source_span: Some(icu.source_span), ..Default::default() },
        xref,
    });

    if let Some(view) = job.view_mut(view_xref) {
        view.create.push(end_op);
    }
}

/// Ingests a placeholder of an ICU: a text or an interpolation.
fn ingest_icu_placeholder<'a>(
    job: &mut ComponentCompilationJob<'a>,
    view_xref: XrefId,
    name: Ident<'a>,
    placeholder: R3IcuPlaceholder<'a>,
) {
    match placeholder {
        R3IcuPlaceholder::Text(text) => ingest_text(job, view_xref, text, Some(name)),
        R3IcuPlaceholder::BoundText(text) => ingest_bound_text(job, view_xref, text, Some(name)),
    }
}

/// Splits a namespaced name like `:svg:path` into (namespace_key, element_name).
///
/// Ported from Angular's `splitNsName` in `src/ml_parser/tags.ts`.
fn split_ns_name(name: &str) -> (Option<&str>, &str) {
    if name.starts_with(':') {
        // Format is `:namespace:element` (e.g., `:svg:path`)
        if let Some(colon_idx) = name[1..].find(':') {
            let namespace_key = &name[1..colon_idx + 1];
            let element_name = &name[colon_idx + 2..];
            return (Some(namespace_key), element_name);
        }
    }
    // No namespace prefix
    (None, name)
}

/// Converts a namespace key to a Namespace enum.
fn namespace_for_key(key: Option<&str>) -> Namespace {
    match key {
        Some("svg") => Namespace::Svg,
        Some("math") => Namespace::Math,
        _ => Namespace::Html,
    }
}

/// Ingests an element node.
///
/// Ported from Angular's `ingestElement` in `template/pipeline/src/ingest.ts`.
fn ingest_element<'a>(
    job: &mut ComponentCompilationJob<'a>,
    view_xref: XrefId,
    element: R3Element<'a>,
) {
    // Validate i18n metadata type
    // Ported from Angular's ingest.ts lines 276-281
    if let Some(ref i18n) = element.i18n {
        match i18n {
            I18nMeta::Message(_) | I18nMeta::Node(I18nNode::TagPlaceholder(_)) => {
                // Valid i18n metadata types
            }
            _ => {
                job.diagnostics.push(
                    OxcDiagnostic::error("Unhandled i18n metadata type for element")
                        .with_label(element.source_span),
                );
                return;
            }
        }
    }

    let xref = job.allocate_xref_id();
    let allocator = job.allocator;

    // Split namespace prefix from element name (e.g., `:svg:path` -> ("svg", "path"))
    let (namespace_key, element_name) = split_ns_name(element.name.as_str());
    let namespace = namespace_for_key(namespace_key);

    // Allocate the stripped element name in the arena
    let tag: Ident<'a> = if namespace_key.is_some() {
        Ident::from(allocator.alloc_str(element_name))
    } else {
        element.name.clone()
    };

    // Process local references
    let local_refs = ingest_references_owned(allocator, element.references);

    // Always create ElementStart/ElementEnd pairs, even for void/self-closing elements.
    // The empty_elements phase will collapse them to Element when appropriate.
    // This matches TypeScript Angular's ingest.ts which always creates start/end pairs.
    //
    // This is important because when there are listeners (outputs) on a void element,
    // the listener ops are placed between start and end, preventing collapse.
    // For example: <input (change)="..."/> should produce:
    //   domElementStart(0, "input", 1);
    //   domElementEnd();
    // Not: domElement(0, "input", 1);

    // Clone tag for use in listener naming
    let tag_for_listeners = tag.clone();

    // Extract i18n placeholder if element is inside an i18n block (TagPlaceholder)
    // Ported from Angular's ingest.ts line 291
    let i18n_placeholder = if let Some(I18nMeta::Node(I18nNode::TagPlaceholder(tag_placeholder))) =
        &element.i18n
    {
        Some(I18nPlaceholder::new(
            tag_placeholder.start_name.clone(),
            if tag_placeholder.is_void { None } else { Some(tag_placeholder.close_name.clone()) },
        ))
    } else {
        None
    };

    // Element with children: ElementStart ... ElementEnd
    let start_op = CreateOp::ElementStart(ElementStartOp {
        base: CreateOpBase { source_span: Some(element.start_source_span), ..Default::default() },
        whole_source_span: Some(element.source_span),
        xref,
        tag,
        slot: None,
        namespace,
        attribute_namespace: None,
        local_refs,
        local_refs_index: None, // Set by local_refs phase
        non_bindable: false,
        i18n_placeholder,
        attributes: None, // Set by const_collection phase
    });

    if let Some(view) = job.view_mut(view_xref) {
        view.create.push(start_op);
    }

    // Ingest static attributes (must happen BEFORE bound inputs for proper order)
    // Static attributes are ingested as BindingOp with BindingKind::Attribute
    // so that binding_specialization can detect ngNonBindable and other special attributes.
    // Note: We preserve i18n metadata for i18n-marked text attributes (e.g., tooltip="text" i18n-tooltip)
    // Element attributes are not structural template attributes
    // Angular looks attributes up under the element's full name, which already
    // carries any `:svg:` / `:math:` prefix.
    ingest_static_attributes_with_i18n(
        job,
        view_xref,
        xref,
        element.name.as_str(),
        &element.attributes,
        false,
    );

    // Ingest bindings BEFORE children to ensure update ops are in slot order.
    // This matches Angular's TypeScript implementation in ingest.ts.
    ingest_bindings_owned(
        job,
        view_xref,
        xref,
        Some(tag_for_listeners),
        element.inputs,
        element.outputs,
    );

    // Match TypeScript's buggy condition that ALWAYS allocates an I18nAttributesOp for every element.
    // In TypeScript (ingest.ts line 1416): `if (bindings.some((b) => b?.i18nMessage) !== null)`
    // This is always true because: `Array.some()` returns boolean, and `boolean !== null` is true.
    // This causes TypeScript to allocate an extra xref for EVERY element, which affects the
    // variable counter offset. We need to match this behavior for compatibility.
    let i18n_attrs_xref = job.allocate_xref_id();
    let i18n_attrs_op = CreateOp::I18nAttributes(I18nAttributesOp {
        base: CreateOpBase::default(),
        xref: i18n_attrs_xref,
        handle: I18nSlotHandle::Single(SlotId(0)), // Will be computed during slot allocation
        target: xref,
        configs: Vec::new_in(&allocator),
        i18n_attributes_config: None,
    });

    if let Some(view) = job.view_mut(view_xref) {
        view.create.push(i18n_attrs_op);
    }

    // Start i18n block if element has i18n Message metadata AND has children.
    // Skip i18n for elements with no content (e.g., self-closing elements with i18n attr).
    // An ngNonBindable element is the exception: its message comes from its HTML
    // children, and its ICU children are dropped from the R3 children
    // (`NonBindableVisitor.visitExpansion`), so Angular still starts the block for it.
    // Ported from Angular's ingest.ts lines 300-307
    let i18n_block_id = if let Some(I18nMeta::Message(ref message)) = element.i18n {
        let non_bindable_with_message = !message.message_string.is_empty()
            && element.attributes.iter().any(|attr| attr.name.as_str() == "ngNonBindable");
        if element.children.is_empty() && !non_bindable_with_message {
            None
        } else {
            let i18n_xref = job.allocate_xref_id();
            let instance_id = message.instance_id;

            // Store i18n message metadata keyed by instance_id
            let metadata = I18nMessageMetadata::from_message(allocator, message);
            job.i18n_message_metadata.insert(instance_id, metadata);

            // Create I18nStartOp
            let i18n_start = CreateOp::I18nStart(I18nStartOp {
                base: CreateOpBase {
                    source_span: Some(element.start_source_span),
                    ..Default::default()
                },
                xref: i18n_xref,
                slot: None,
                context: None,              // Will be set by create_i18n_contexts phase
                message: Some(instance_id), // Instance ID for metadata lookup
                i18n_placeholder: None,     // Root i18n block has no placeholder
                sub_template_index: None,   // Will be set by propagate_i18n_blocks phase
                root: None,                 // Root i18n block has no root
                message_index: None,        // Will be set by i18n_const_collection phase
            });

            if let Some(view) = job.view_mut(view_xref) {
                view.create.push(i18n_start);
            }

            Some(i18n_xref)
        }
    } else {
        None
    };

    // Ingest children (consuming them)
    for child in element.children {
        ingest_node(job, view_xref, child);
    }

    // The source span for the end op is typically the element closing tag. However, if no closing tag
    // exists, such as in `<input>`, we use the start source span instead. Usually the start and end
    // instructions will be collapsed into one `element` instruction, negating the purpose of this
    // fallback, but in cases when it is not collapsed (such as an input with a binding), we still
    // want to map the end instruction to the main element.
    let end_source_span = element.end_source_span.or(Some(element.start_source_span));

    // End i18n block before ElementEnd
    // Ported from Angular's ingest.ts lines 329-335
    if let Some(i18n_xref) = i18n_block_id {
        let i18n_end = CreateOp::I18nEnd(I18nEndOp {
            base: CreateOpBase { source_span: end_source_span, ..Default::default() },
            xref: i18n_xref,
        });

        if let Some(view) = job.view_mut(view_xref) {
            view.create.push(i18n_end);
        }
    }

    let end_op = CreateOp::ElementEnd(ElementEndOp {
        base: CreateOpBase { source_span: end_source_span, ..Default::default() },
        xref,
    });

    if let Some(view) = job.view_mut(view_xref) {
        view.create.push(end_op);
    }
}

/// Whether the static attribute `name` is a `class` or `style` that `later` repeats. Angular's
/// `deduplicateTextBindings` keeps only the last one; static attributes are extracted before that
/// phase here.
fn is_repeated_class_or_style(name: &Ident<'_>, later: &[R3TextAttribute<'_>]) -> bool {
    matches!(name.as_str(), "class" | "style") && later.iter().any(|attr| attr.name == *name)
}

/// Ingests static attributes from R3TextAttribute, preserving i18n metadata.
///
/// This version takes R3TextAttribute directly so it can access the i18n field.
/// For i18n-marked text attributes (e.g., `tooltip="text" i18n-tooltip="same-key"`),
/// we create an i18n_message xref to ensure proper context assignment in later phases.
///
/// Ported from Angular's ingestElementBindings which passes attr.i18n to createBindingOp
/// (ingest.ts lines 1315-1332).
fn ingest_static_attributes_with_i18n<'a>(
    job: &mut ComponentCompilationJob<'a>,
    view_xref: XrefId,
    element_xref: XrefId,
    security_tag: &str,
    attributes: &[R3TextAttribute<'a>],
    is_structural_template_attribute: bool,
) {
    use crate::output::ast::{LiteralExpr, LiteralValue, OutputExpression};

    let allocator = job.allocator;
    // Before v20.2 a static `animate.*` is a plain attribute.
    let animate = job.angular_version.is_none_or(|v| v.supports_animate_instructions());

    for (index, attr) in attributes.iter().enumerate() {
        let name = attr.name.clone();
        if is_repeated_class_or_style(&name, &attributes[index + 1..]) {
            continue;
        }
        let value = attr.value.clone();
        // `domSchema.securityContext(tag, attr.name, true)` in Angular's ingest.
        let security_context = crate::schema::get_security_context_for(
            security_tag,
            name.as_str(),
            job.angular_version,
        );

        // ngNonBindable and animate.* require special handling
        if name.as_str() == "ngNonBindable" || (animate && name.as_str().starts_with("animate.")) {
            let literal_expr = OutputExpression::Literal(Box::new_in(
                LiteralExpr { value: LiteralValue::String(value), source_span: None },
                &allocator,
            ));
            let value_expr = IrExpression::OutputExpr(Box::new_in(literal_expr, &allocator));

            let binding = BindingOp {
                base: UpdateOpBase { source_span: Some(attr.source_span), ..Default::default() },
                target: element_xref,
                kind: BindingKind::Attribute,
                name,
                expression: Box::new_in(value_expr, &allocator),
                unit: None,
                security_context,
                i18n_message: None,
                is_text_attribute: true,
            };

            if let Some(view) = job.view_mut(view_xref) {
                view.update.push(UpdateOp::Binding(binding));
            }
            continue;
        }

        // Handle i18n message if present (for i18n-* attribute markers)
        // This matches Angular's asMessage(attr.i18n) in ingest.ts line 1329
        //
        // Angular TS stores the i18n.Message object reference directly. We store the
        // instance_id as a dedup key. When the SAME attribute is encountered twice
        // (once for the conditional via ingestControlFlowInsertionPoint, once for the
        // element via this function), they share the same instance_id since it's assigned
        // during parsing and survives moves/copies.
        //
        // Different attributes (even with the same content) get DIFFERENT instance_ids,
        // which is crucial for correct const deduplication.
        let i18n_message = if let Some(I18nMeta::Message(ref message)) = attr.i18n {
            let instance_id = message.instance_id;

            // Store i18n message metadata for later phases (only if not already stored)
            if !job.i18n_message_metadata.contains_key(&instance_id) {
                let metadata = I18nMessageMetadata::from_message(allocator, message);
                job.i18n_message_metadata.insert(instance_id, metadata);
            }

            Some(instance_id)
        } else {
            None
        };

        // All other static attributes go to the create list as ExtractedAttributeOp
        let literal_expr = OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::String(value), source_span: None },
            &allocator,
        ));
        let value_expr = IrExpression::OutputExpr(Box::new_in(literal_expr, &allocator));

        // Use Template kind for structural template attributes, Attribute otherwise
        let binding_kind = if is_structural_template_attribute {
            BindingKind::Template
        } else {
            BindingKind::Attribute
        };

        // Split namespace from attribute name (e.g., `:xmlns:xlink` → namespace="xmlns", name="xlink")
        let (ns, local_name) = split_ns_name(name.as_str());
        let namespace = ns.map(|n| Ident::from(n));
        let local_name = Ident::from(local_name);

        let extracted = ExtractedAttributeOp {
            base: CreateOpBase::default(),
            target: element_xref,
            binding_kind,
            namespace,
            name: local_name,
            value: Some(Box::new_in(value_expr, &allocator)),
            security_context,
            truthy_expression: false,
            i18n_context: None,
            i18n_message,
            trusted_value_fn: None,
        };

        // See `static_control_op`: we extract the attribute here, so the
        // control phase needs a `Control` op at its update position. Angular
        // matches the local name, so a namespaced `xlink:ngModel` counts too.
        // Both callers pass `false` today: structural attributes (`*ngModel`)
        // go through `ingest_template_bindings` and stay in the update list
        // as `Template` bindings, which the control phase pairs itself. The
        // guard keeps a future structural caller from duplicating the pair.
        let control = if is_structural_template_attribute {
            None
        } else {
            static_control_op(
                job,
                element_xref,
                local_name,
                security_context,
                Some(attr.source_span),
            )
        };

        if let Some(view) = job.view_mut(view_xref) {
            view.create.push(CreateOp::ExtractedAttribute(extracted));
            if let Some(control) = control {
                view.update.push(control);
            }
        }
    }
}

/// Returns the `Control` op for a static `formControlName` / `ngModel`
/// attribute, or `None` when the attribute emits no control instructions.
///
/// Angular keeps static attributes in the update list as `Attribute` ops until
/// `extractAttributes`, so `specializeControlProperties` pairs a static
/// `formControlName` / `ngModel` with `ɵɵcontrolCreate()` / `ɵɵcontrol()` on
/// v22+. We extract non-structural static attributes during ingest, so the
/// control phase never sees an `Attribute` op for them. (Text structural
/// attributes such as `<input *ngModel>` need no help: `specialize_bindings`
/// already turns their `Template` binding into an `Attribute` op.) The caller
/// pushes this op into the update list where Angular's `Attribute` op would
/// be. `specialize_control_properties` adds the matching `ControlCreate` op,
/// or drops this op when the target has no valid anchor (for example a
/// template on v22.2+).
fn static_control_op<'a>(
    job: &ComponentCompilationJob<'a>,
    target: XrefId,
    name: Ident<'a>,
    security_context: SecurityContext,
    source_span: Option<oxc_span::Span>,
) -> Option<UpdateOp<'a>> {
    let extended = job.angular_version.is_none_or(|v| v.supports_extended_control_properties());
    is_control_eligible(name.as_str(), crate::ir::enums::OpKind::Attribute, extended).then(|| {
        UpdateOp::Control(ControlOp {
            base: UpdateOpBase { source_span, ..Default::default() },
            target,
            name,
            expression: create_placeholder_expression(job.allocator),
            security_context,
            arguments: ControlArguments::None,
        })
    })
}

/// Ingests a single static attribute.
///
/// This is used for processing template_attrs in order, where we need to handle
/// each attribute inline rather than batching them. This maintains the correct
/// attribute ordering (e.g., "ngFor" before "ngForOf" in `*ngFor="let item of items"`).
///
/// For structural template attributes (`is_structural_template_attribute=true`), this creates
/// a BindingOp with `is_text_attribute=true` that goes to the update list. This ensures that
/// both text and bound structural template attributes go through the same code path and maintain
/// their original order when extracted by the attribute_extraction phase.
///
/// For regular attributes, this creates an ExtractedAttributeOp directly in the create list.
///
/// Ported from Angular's `createTemplateBinding` in ingest.ts which always creates BindingOp
/// for structural template attributes (lines 1697-1709).
fn ingest_single_static_attribute<'a>(
    job: &mut ComponentCompilationJob<'a>,
    view_xref: XrefId,
    element_xref: XrefId,
    security_tag: &str,
    name: Ident<'a>,
    value: Ident<'a>,
    is_structural_template_attribute: bool,
) {
    use crate::output::ast::{LiteralExpr, LiteralValue, OutputExpression};

    let allocator = job.allocator;
    // `domSchema.securityContext(tag, attr.name, true)` in Angular's ingest.
    let security_context =
        crate::schema::get_security_context_for(security_tag, name.as_str(), job.angular_version);

    let literal_expr = OutputExpression::Literal(Box::new_in(
        LiteralExpr { value: LiteralValue::String(value), source_span: None },
        &allocator,
    ));
    let value_expr = IrExpression::OutputExpr(Box::new_in(literal_expr, &allocator));

    if is_structural_template_attribute {
        // For structural template attributes, create a BindingOp that goes to the update list.
        // This matches Angular's behavior where createTemplateBinding returns BindingOp for
        // structural template attributes, and they're all pushed to the update list together.
        // This ensures correct ordering when attribute_extraction processes them later.
        let op = UpdateOp::Binding(BindingOp {
            base: UpdateOpBase::default(),
            target: element_xref,
            kind: BindingKind::Template,
            name,
            expression: Box::new_in(value_expr, &allocator),
            unit: None,
            security_context,
            i18n_message: None,
            is_text_attribute: true,
        });

        if let Some(view) = job.view_mut(view_xref) {
            view.update.push(op);
        }
    } else {
        // For regular (non-structural) attributes, create ExtractedAttributeOp directly
        // Split namespace from attribute name (e.g., `:xmlns:xlink` → namespace="xmlns", name="xlink")
        let (ns, local_name) = split_ns_name(name.as_str());
        let namespace = ns.map(|n| Ident::from(n));
        let local_name = Ident::from(local_name);

        let extracted = ExtractedAttributeOp {
            base: CreateOpBase::default(),
            target: element_xref,
            binding_kind: BindingKind::Attribute,
            namespace,
            name: local_name,
            value: Some(Box::new_in(value_expr, &allocator)),
            security_context,
            truthy_expression: false,
            i18n_context: None,
            i18n_message: None,
            trusted_value_fn: None,
        };

        if let Some(view) = job.view_mut(view_xref) {
            view.create.push(CreateOp::ExtractedAttribute(extracted));
        }
    }
}

/// Ingests bindings by taking ownership of the input/output vectors.
fn ingest_bindings_owned<'a>(
    job: &mut ComponentCompilationJob<'a>,
    view_xref: XrefId,
    element_xref: XrefId,
    tag: Option<Ident<'a>>,
    inputs: Vec<'a, R3BoundAttribute<'a>>,
    outputs: Vec<'a, R3BoundEvent<'a>>,
) {
    // Ingest input bindings, consuming them
    for input in inputs {
        ingest_binding_owned(job, view_xref, element_xref, input, false);
    }

    // Ingest output bindings (listeners), consuming them
    for output in outputs {
        ingest_listener_owned(job, view_xref, element_xref, tag.clone(), output);
    }
}

/// Ingests a binding by taking ownership, moving the expression.
///
/// `is_structural_template_attribute` indicates whether this binding comes from a structural
/// directive syntax (e.g., `*ngIf`, `*cdkPortal`). If true and the binding type is Property,
/// the binding kind will be set to Template instead of Property. This ensures that structural
/// directive bindings are correctly extracted with the Template marker in the consts array.
fn ingest_binding_owned<'a>(
    job: &mut ComponentCompilationJob<'a>,
    view_xref: XrefId,
    element_xref: XrefId,
    input: R3BoundAttribute<'a>,
    is_structural_template_attribute: bool,
) {
    use crate::ast::expression::BindingType;

    let allocator = job.allocator;

    // Map R3 BindingType to IR BindingKind
    // For structural template attributes, use Template instead of Property
    // Ported from Angular's isStructuralTemplateAttribute handling in ingest.ts
    let binding_kind = match input.binding_type {
        BindingType::Property => {
            if is_structural_template_attribute {
                BindingKind::Template
            } else {
                BindingKind::Property
            }
        }
        BindingType::Attribute => BindingKind::Attribute,
        BindingType::Class => BindingKind::ClassName,
        BindingType::Style => BindingKind::StyleProperty,
        BindingType::TwoWay => BindingKind::TwoWayProperty,
        BindingType::Animation => BindingKind::Animation,
        BindingType::LegacyAnimation => BindingKind::LegacyAnimation,
    };

    // Convert the binding expression to IR, handling pipes and safe navigation.
    // This makes pipes visible to the pipe_creation phase.
    // For interpolated attributes (e.g., title="{{ 'text' | i18n }}"), use
    // convert_interpolation_to_ir to properly extract pipes from the interpolation.
    let expression = if matches!(&input.value, AngularExpression::Interpolation(_)) {
        // Angular: `Object.keys(asMessage(i18nMeta)?.placeholders ?? {})`, i.e. the message's
        // unique placeholder names in first-seen order.
        let mut i18n_placeholders: Vec<'_, Ident<'_>> = Vec::new_in(&allocator);
        if let Some(I18nMeta::Message(message)) = &input.i18n {
            for node in &message.nodes {
                if let I18nNode::Placeholder(ph) = node
                    && !i18n_placeholders.contains(&ph.name)
                {
                    i18n_placeholders.push(ph.name);
                }
            }
        }
        // Angular's `ir.Interpolation` constructor throws when the message has placeholders
        // but not one per expression, e.g. `title="{{x}} {{x}}" i18n-title` (one unique
        // placeholder, two expressions). Same in 19.2.25 to 22.4.0-next.1.
        if let AngularExpression::Interpolation(interp) = &input.value {
            let (placeholders, expressions) = (i18n_placeholders.len(), interp.expressions.len());
            if placeholders != 0 && placeholders != expressions {
                job.emit_error(format!(
                    "Expected {expressions} placeholders to match interpolation expression count, but got {placeholders}"
                ));
            }
        }
        convert_interpolation_to_ir_with_i18n_placeholders(
            job,
            input.value,
            i18n_placeholders,
            input.source_span,
        )
    } else {
        convert_ast_to_ir(job, input.value, None)
    };

    let i18n_message = record_binding_i18n_message(job, input.i18n.as_ref());

    // Create a generic Binding op that will be specialized during binding_specialization phase
    let op = UpdateOp::Binding(BindingOp {
        base: UpdateOpBase { source_span: Some(input.source_span), ..Default::default() },
        target: element_xref,
        kind: binding_kind,
        name: input.name,
        expression,
        unit: input.unit,
        security_context: input.security_context,
        i18n_message,
        is_text_attribute: false,
    });

    if let Some(view) = job.view_mut(view_xref) {
        view.update.push(op);
    }
}

/// Ingests a listener by taking ownership.
///
/// Handles Chain expressions in event handlers by extracting all statements.
/// For example, `(blur)="isInputFocused.set(false); onTouch()"` produces:
/// - handler_ops: [ExpressionStatement(isInputFocused.set(false))]
/// - handler_expression: onTouch()
///
/// Ported from Angular's `makeListenerHandlerOps` in ingest.ts.
fn ingest_listener_owned<'a>(
    job: &mut ComponentCompilationJob<'a>,
    view_xref: XrefId,
    element_xref: XrefId,
    tag: Option<Ident<'a>>,
    output: R3BoundEvent<'a>,
) {
    let allocator = job.allocator;

    // Extract expressions from Chain if present, otherwise wrap single expression in a vec
    // Ported from Angular's makeListenerHandlerOps:
    // let handlerExprs: e.AST[] = handler instanceof e.Chain ? handler.expressions : [handler];
    let handler_exprs: std::vec::Vec<AngularExpression<'a>> =
        if let AngularExpression::Chain(chain) = output.handler {
            // Unbox the Chain to take ownership of the expressions
            let chain = chain.unbox();
            chain.expressions.into_iter().collect()
        } else {
            vec![output.handler]
        };

    // Check if this is a two-way binding
    let op = if output.event_type == ParsedEventType::TwoWay {
        // For two-way bindings, create TwoWayListenerOp with handler_ops
        // Ported from Angular's makeTwoWayListenerHandlerOps in ingest.ts
        // Two-way bindings should only have a single expression
        let handler_expr = if handler_exprs.len() == 1 {
            let expr = handler_exprs.into_iter().next();
            if let Some(e) = expr {
                convert_ast_to_ir(job, e, Some(job.skip_leading_trivia(output.handler_span)))
            } else {
                // Empty handler - create empty expression
                Box::new_in(
                    IrExpression::Empty(Box::new_in(
                        crate::ir::expression::EmptyExpr { source_span: None },
                        &allocator,
                    )),
                    &allocator,
                )
            }
        } else {
            // Multiple expressions in two-way binding - this is validated during parsing,
            // but we handle gracefully by using the last expression
            let expr = handler_exprs.into_iter().last();
            if let Some(e) = expr {
                convert_ast_to_ir(job, e, Some(job.skip_leading_trivia(output.handler_span)))
            } else {
                Box::new_in(
                    IrExpression::Empty(Box::new_in(
                        crate::ir::expression::EmptyExpr { source_span: None },
                        &allocator,
                    )),
                    &allocator,
                )
            }
        };

        let mut handler_ops = Vec::new_in(&allocator);

        // Create $event reference
        let event_ref = IrExpression::LexicalRead(Box::new_in(
            LexicalReadExpr { name: Ident::from("$event"), source_span: None },
            &allocator,
        ));

        // Create TwoWayBindingSetExpr(handlerExpr, $event)
        let two_way_set_expr = IrExpression::TwoWayBindingSet(Box::new_in(
            TwoWayBindingSetExpr {
                target: handler_expr,
                value: Box::new_in(event_ref.clone_in(allocator), &allocator),
                source_span: Some(output.source_span),
            },
            &allocator,
        ));

        // Wrap in output expression statement: ExpressionStatement(TwoWayBindingSetExpr)
        let expr_stmt = crate::output::ast::OutputStatement::Expression(Box::new_in(
            crate::output::ast::ExpressionStatement {
                expr: OutputExpression::WrappedIrNode(Box::new_in(
                    crate::output::ast::WrappedIrExpr {
                        node: Box::new_in(two_way_set_expr, &allocator),
                        source_span: Some(output.source_span),
                    },
                    &allocator,
                )),
                source_span: Some(output.source_span),
            },
            &allocator,
        ));
        handler_ops.push(UpdateOp::Statement(StatementOp {
            base: UpdateOpBase::default(),
            statement: expr_stmt,
        }));

        // Create return statement: return $event
        let return_stmt = crate::output::ast::OutputStatement::Return(Box::new_in(
            crate::output::ast::ReturnStatement {
                value: OutputExpression::WrappedIrNode(Box::new_in(
                    crate::output::ast::WrappedIrExpr {
                        node: Box::new_in(event_ref, &allocator),
                        source_span: None,
                    },
                    &allocator,
                )),
                source_span: None,
            },
            &allocator,
        ));
        handler_ops.push(UpdateOp::Statement(StatementOp {
            base: UpdateOpBase::default(),
            statement: return_stmt,
        }));

        CreateOp::TwoWayListener(TwoWayListenerOp {
            base: CreateOpBase { source_span: Some(output.source_span), ..Default::default() },
            target: element_xref,
            target_slot: SlotId(0), // Will be set during slot allocation
            tag,
            name: output.name,
            handler_ops,
            handler_fn_name: None,
        })
    } else {
        // Regular listener - handles Chain expressions (sequence of statements)
        // Ported from Angular's makeListenerHandlerOps in ingest.ts:
        // - All expressions except the last become ExpressionStatement ops in handler_ops
        // - The last expression becomes the handler_expression (wrapped in return)
        let mut handler_ops = Vec::new_in(&allocator);
        let mut handler_expr: Option<Box<'a, IrExpression<'a>>> = None;

        let exprs_count = handler_exprs.len();
        for (i, expr) in handler_exprs.into_iter().enumerate() {
            let ir_expr =
                convert_ast_to_ir(job, expr, Some(job.skip_leading_trivia(output.handler_span)));

            if i == exprs_count - 1 {
                // Last expression becomes handler_expression
                handler_expr = Some(ir_expr);
            } else {
                // Non-last expressions become ExpressionStatement ops
                let expr_stmt = crate::output::ast::OutputStatement::Expression(Box::new_in(
                    crate::output::ast::ExpressionStatement {
                        expr: OutputExpression::WrappedIrNode(Box::new_in(
                            crate::output::ast::WrappedIrExpr {
                                node: ir_expr,
                                source_span: Some(output.source_span),
                            },
                            &allocator,
                        )),
                        source_span: Some(output.source_span),
                    },
                    &allocator,
                ));
                handler_ops.push(UpdateOp::Statement(StatementOp {
                    base: UpdateOpBase::default(),
                    statement: expr_stmt,
                }));
            }
        }

        if output.event_type == ParsedEventType::Animation {
            let op = create_animation_listener_op(
                allocator,
                element_xref,
                tag,
                false,
                output.name,
                handler_ops,
                handler_expr,
                output.source_span,
            );
            if let Some(view) = job.view_mut(view_xref) {
                view.create.push(op);
            }
            return;
        }

        // Match Angular's createListenerOp:
        //   isLegacyAnimationListener = legacyAnimationPhase !== null
        // The raw phase string is preserved verbatim so that bogus phases (e.g.
        // `@anim.foo`) still emit `ɵɵsyntheticHostListener("@anim.foo", fn)`,
        // matching Angular's reference output.
        let (is_animation_listener, legacy_animation_phase) = match output.event_type {
            ParsedEventType::LegacyAnimation => {
                let phase = output.phase.clone();
                (phase.is_some(), phase)
            }
            _ => (false, None),
        };

        CreateOp::Listener(ListenerOp {
            base: CreateOpBase { source_span: Some(output.source_span), ..Default::default() },
            target: element_xref,
            target_slot: SlotId(0), // Will be set during slot allocation
            tag,
            host_listener: false, // Template listeners are not host listeners
            name: output.name,
            handler_expression: handler_expr,
            handler_ops,
            handler_fn_name: None,
            consume_fn_name: None,
            is_animation_listener,
            legacy_animation_phase,
            event_target: output.target,
            consumes_dollar_event: false, // Set during resolve_dollar_event phase
        })
    };

    if let Some(view) = job.view_mut(view_xref) {
        view.create.push(op);
    }
}

/// Creates the `AnimationListenerOp` for an `(animate.enter)` / `(animate.leave)` event.
///
/// The last handler expression is returned, as in Angular's `makeListenerHandlerOps`.
#[allow(clippy::too_many_arguments)]
fn create_animation_listener_op<'a>(
    allocator: &'a oxc_allocator::Allocator,
    target: XrefId,
    tag: Option<Ident<'a>>,
    host_listener: bool,
    name: Ident<'a>,
    mut handler_ops: Vec<'a, UpdateOp<'a>>,
    handler_expr: Option<Box<'a, IrExpression<'a>>>,
    source_span: oxc_span::Span,
) -> CreateOp<'a> {
    if let Some(expr) = handler_expr {
        let return_stmt = crate::output::ast::OutputStatement::Return(Box::new_in(
            crate::output::ast::ReturnStatement {
                value: OutputExpression::WrappedIrNode(Box::new_in(
                    crate::output::ast::WrappedIrExpr {
                        node: expr,
                        source_span: Some(source_span),
                    },
                    &allocator,
                )),
                source_span: Some(source_span),
            },
            &allocator,
        ));
        handler_ops.push(UpdateOp::Statement(StatementOp {
            base: UpdateOpBase::default(),
            statement: return_stmt,
        }));
    }
    let phase =
        if name.as_str().ends_with("enter") { AnimationKind::Enter } else { AnimationKind::Leave };
    CreateOp::AnimationListener(AnimationListenerOp {
        base: CreateOpBase { source_span: Some(source_span), ..Default::default() },
        target,
        target_slot: SlotId(0), // Will be set during slot allocation
        tag,
        host_listener,
        name,
        handler_ops,
        handler_fn_name: None,
        phase,
        consumes_dollar_event: false, // Set during resolve_dollar_event phase
    })
}

/// Checks if a template is an explicit `<ng-template>` (as opposed to a structural directive).
/// Ported from Angular's `isPlainTemplate` in `ingest.ts`. The namespace is
/// stripped, so `<svg><ng-template>` (`:svg:ng-template`) is plain too.
fn is_plain_template(tag_name: &Option<Ident>) -> bool {
    tag_name.as_ref().is_some_and(|tag| split_ns_name(tag.as_str()).1 == NG_TEMPLATE_TAG_NAME)
}

/// Ingests a template (ng-template or structural directive).
///
/// Ported from Angular's `ingestTemplate` in `template/pipeline/src/ingest.ts`.
fn ingest_template<'a>(
    job: &mut ComponentCompilationJob<'a>,
    view_xref: XrefId,
    template: R3Template<'a>,
) {
    // Validate i18n metadata type
    // Ported from Angular's ingest.ts lines 342-347
    if let Some(ref i18n) = template.i18n {
        match i18n {
            I18nMeta::Message(_) | I18nMeta::Node(I18nNode::TagPlaceholder(_)) => {
                // Valid i18n metadata types
            }
            _ => {
                job.diagnostics.push(
                    OxcDiagnostic::error("Unhandled i18n metadata type for template")
                        .with_label(template.source_span),
                );
                return;
            }
        }
    }

    let allocator = job.allocator;

    // Determine template kind: NgTemplate for explicit <ng-template>, Structural for *ngIf etc.
    // Ported from Angular's `isPlainTemplate` check in `ingestTemplate`.
    let template_kind = if is_plain_template(&template.tag_name) {
        TemplateKind::NgTemplate
    } else {
        TemplateKind::Structural
    };

    // Extract i18n message data and spans before consuming the template
    // Ported from Angular's ingest.ts lines 384-397
    let i18n_message = if template_kind == TemplateKind::NgTemplate {
        if let Some(I18nMeta::Message(ref message)) = template.i18n {
            let instance_id = message.instance_id;
            // Clone legacy_ids using the allocator
            Some((instance_id, I18nMessageMetadata::from_message(allocator, message)))
        } else {
            None
        }
    } else {
        None
    };
    let template_start_span = template.start_source_span;
    let template_end_span = template.end_source_span;

    // Destructure template to control ownership - we need references early for TemplateOp,
    // but children and variables need to be used later (after bindings/i18n processing).
    // This matches Angular's order in ingest.ts lines 374-382.
    let R3Template {
        tag_name,
        attributes,
        inputs,
        outputs,
        template_attrs,
        children,
        references,
        variables,
        i18n,
        ..
    } = template;

    // Extract i18n placeholder if template is inside an i18n block (TagPlaceholder).
    // Ported from Angular's ingest.ts line 357:
    //   const i18nPlaceholder = tmpl.i18n instanceof i18n.TagPlaceholder ? tmpl.i18n : undefined;
    let i18n_placeholder = if let Some(I18nMeta::Node(I18nNode::TagPlaceholder(tag_placeholder))) =
        &i18n
    {
        Some(I18nPlaceholder::new(
            tag_placeholder.start_name.clone(),
            if tag_placeholder.is_void { None } else { Some(tag_placeholder.close_name.clone()) },
        ))
    } else {
        None
    };

    // Create embedded view for template content.
    // In TypeScript, allocateView() returns the embedded view, and its xref is used as the
    // TemplateOp's xref. There is NO separate xref allocation - TemplateOp.xref IS the embedded
    // view's xref.
    let xref = job.allocate_view(Some(view_xref));

    // Parse namespace from tag name (e.g., `:svg:path` → ("svg", "path")).
    // Matches TypeScript's ingestTemplate (lines 351-358 in ingest.ts):
    //   let tagNameWithoutNamespace = tmpl.tagName;
    //   if (tmpl.tagName) {
    //     [namespacePrefix, tagNameWithoutNamespace] = splitNsName(tmpl.tagName);
    //   }
    //   const namespace = namespaceForKey(namespacePrefix);
    let (namespace_key, tag_name_without_namespace) =
        tag_name.as_ref().map_or((None, None), |tag| {
            let (ns, stripped) = split_ns_name(tag.as_str());
            (ns, Some(stripped))
        });
    let namespace = namespace_for_key(namespace_key);

    // Compute fn_name_suffix from stripped tag name, matching TypeScript's behavior.
    // TypeScript (lines 359-360):
    //   const functionNameSuffix = tagNameWithoutNamespace === null
    //     ? '' : prefixWithNamespace(tagNameWithoutNamespace, namespace);
    // prefixWithNamespace returns `:svg:tagName` for SVG, `:math:tagName` for Math, or just
    // `tagName` for HTML. The sanitizeIdentifier function later replaces non-word chars with `_`.
    let fn_name_suffix = tag_name_without_namespace.map(|stripped_tag| {
        let suffix = prefix_with_namespace(stripped_tag, namespace);
        Ident::from(allocator.alloc_str(&suffix))
    });

    // Build the tag atom from the stripped tag name (without namespace prefix).
    // TypeScript passes `tagNameWithoutNamespace` to createTemplateOp (line 367).
    let tag = tag_name_without_namespace.map(|s| Ident::from(allocator.alloc_str(s)));
    let listener_tag = tag.clone();

    // Convert references to local refs - needed for template op creation
    let local_refs = ingest_references_owned(allocator, references);

    // Create template op in parent view
    // Note: xref and embedded_view are the SAME value, matching TypeScript's design where
    // TemplateOp.xref IS the embedded view's xref.
    let op = CreateOp::Template(TemplateOp {
        base: CreateOpBase { source_span: Some(template_start_span), ..Default::default() },
        xref,
        embedded_view: xref,
        slot: None,
        tag,
        namespace,
        template_kind,
        fn_name_suffix,
        block: None,
        decl_count: None,
        vars: None,
        attributes: None, // Set by attribute extraction phase
        local_refs,
        local_refs_index: None, // Set by local_refs extraction phase
        i18n_placeholder,
    });

    if let Some(view) = job.view_mut(view_xref) {
        view.create.push(op);
    }

    // Process template_attrs (structural directive bindings like *ngIf, *ngFor, *cdkPortal).
    // These create property bindings that will appear in the update phase (rf & 2).
    // The is_structural_template_attribute=true flag ensures these bindings are extracted
    // with BindingKind::Template, which places them under the Template marker in the consts.
    //
    // IMPORTANT: Process each attribute in order as it appears in template_attrs.
    // Angular's ingestTemplateBindings iterates through templateAttrs and processes each one
    // inline, maintaining the original order (e.g., "ngFor" before "ngForOf").
    // Previously, we collected Text attrs separately which broke the ordering.
    // Ported from Angular's `ingestTemplateBindings` in ingest.ts (lines 1434-1469).
    for template_attr in template_attrs {
        match template_attr {
            R3TemplateAttr::Bound(input) => {
                use crate::ast::expression::BindingType;
                // `createTemplateBinding` drops a bound attribute or animation binding of a
                // structural template (`*:xlink:href="x"` from 22.3.0-rc.0).
                if template_kind == TemplateKind::Structural
                    && matches!(
                        input.binding_type,
                        BindingType::Attribute
                            | BindingType::Animation
                            | BindingType::LegacyAnimation
                    )
                {
                    continue;
                }
                // Structural template attributes (e.g., ngForOf from *ngFor="let item of items")
                ingest_binding_owned(job, view_xref, xref, input, true);
            }
            R3TemplateAttr::Text(attr) if is_repeated_class_or_style(&attr.name, &attributes) => {}
            R3TemplateAttr::Text(attr) => {
                // Static structural template attributes (e.g., ngFor from *ngFor="let item of items")
                // Process inline to preserve ordering
                ingest_single_static_attribute(
                    job,
                    view_xref,
                    xref,
                    NG_TEMPLATE_TAG_NAME,
                    attr.name,
                    attr.value,
                    true,
                );
            }
        }
    }

    // Process hoisted static attributes from the wrapped element.
    // Ported from Angular's `ingestTemplateBindings` - attributes processing (lines 1471-1501).
    // IMPORTANT: Use ingest_static_attributes_with_i18n to preserve i18n metadata (attr.i18n).
    // Angular's TS passes asMessage(attr.i18n) to createTemplateBinding (ingest.ts line 1497).
    if !attributes.is_empty() {
        // Hoisted attributes from wrapped element are regular attributes, not Template
        // Angular looks template attributes up under `ng-template`, whatever the tag.
        ingest_static_attributes_with_i18n(
            job,
            view_xref,
            xref,
            NG_TEMPLATE_TAG_NAME,
            &attributes,
            false,
        );
    }

    // Process hoisted inputs from the wrapped element (e.g., [class]="..." on <div *ngIf>).
    // These are inputs that were on the wrapped element and need to be bound on the template.
    //
    // For structural directives, these bindings should NOT create update ops because they
    // actually target the child element inside the embedded view, not the template itself.
    // We only create ExtractedAttributeOp for directive matching purposes.
    // Ported from Angular's `createTemplateBinding` (lines 1621-1666 in ingest.ts).
    for input in inputs {
        if template_kind == TemplateKind::Structural {
            // For structural templates, non-structural-template-attribute bindings should not
            // result in an update instruction. They only need ExtractedAttributeOp for directive
            // matching.
            use crate::ast::expression::BindingType;
            match input.binding_type {
                BindingType::Property | BindingType::Class | BindingType::Style => {
                    // Create ExtractedAttributeOp only - no update op.
                    // The actual binding will be created on the child element inside the embedded view.
                    let i18n_message = record_binding_i18n_message(job, input.i18n.as_ref());
                    let extracted = ExtractedAttributeOp {
                        base: CreateOpBase {
                            source_span: Some(input.source_span),
                            ..Default::default()
                        },
                        target: xref,
                        binding_kind: BindingKind::Property,
                        namespace: None,
                        name: input.name,
                        value: None,
                        security_context: input.security_context,
                        truthy_expression: false,
                        i18n_context: None,
                        i18n_message,
                        trusted_value_fn: None,
                    };
                    if let Some(view) = job.view_mut(view_xref) {
                        view.create.push(CreateOp::ExtractedAttribute(extracted));
                    }
                }
                BindingType::TwoWay => {
                    // Create ExtractedAttributeOp with TwoWayProperty kind - no update op.
                    let i18n_message = record_binding_i18n_message(job, input.i18n.as_ref());
                    let extracted = ExtractedAttributeOp {
                        base: CreateOpBase {
                            source_span: Some(input.source_span),
                            ..Default::default()
                        },
                        target: xref,
                        binding_kind: BindingKind::TwoWayProperty,
                        namespace: None,
                        name: input.name,
                        value: None,
                        security_context: input.security_context,
                        truthy_expression: false,
                        i18n_context: None,
                        i18n_message,
                        trusted_value_fn: None,
                    };
                    if let Some(view) = job.view_mut(view_xref) {
                        view.create.push(CreateOp::ExtractedAttribute(extracted));
                    }
                }
                BindingType::Attribute | BindingType::Animation | BindingType::LegacyAnimation => {
                    // For dynamic attribute or animation bindings on structural templates,
                    // skip entirely - they don't show up on the ng-template const array.
                }
            }
        } else {
            // For explicit <ng-template>, process bindings normally.
            // These are not structural template attributes, so use false.
            let input = ng_template_binding_as_property(input);
            ingest_binding_owned(job, view_xref, xref, input, false);
        }
    }

    // Process hoisted outputs from the wrapped element (e.g., (click)="..." on <div *ngIf>).
    // For ng-template: create ListenerOps (the listener is on the template itself).
    // For structural directives: create ExtractedAttributeOps only (the listener is on the
    // child element inside the embedded view, which has its own copy of the outputs).
    // Ported from Angular's `ingestTemplateBindings` (lines 1515-1567 in ingest.ts).
    for output in outputs {
        if template_kind == TemplateKind::NgTemplate {
            // For explicit <ng-template>, create listeners at the template level.
            // Angular's `ingestTemplateBindings` makes a plain listener for every output here,
            // `(animate.enter)` / `(animate.leave)` included.
            let mut output = output;
            if output.event_type == ParsedEventType::Animation {
                output.event_type = ParsedEventType::Regular;
            }
            // Angular passes `templateOp.tag`, the name without its namespace.
            ingest_listener_owned(job, view_xref, xref, listener_tag.clone(), output);
        } else {
            // For structural directives, create ExtractedAttributeOp for directive matching.
            // The actual listener will be created when the child element is ingested.
            // Skip animation listeners as they are excluded from the const array.
            if !matches!(
                output.event_type,
                crate::ast::expression::ParsedEventType::LegacyAnimation
            ) {
                let extracted = ExtractedAttributeOp {
                    base: CreateOpBase {
                        source_span: Some(output.source_span),
                        ..Default::default()
                    },
                    target: xref,
                    binding_kind: BindingKind::Property,
                    namespace: None,
                    name: output.name,
                    value: None,
                    security_context: SecurityContext::None,
                    truthy_expression: false,
                    i18n_context: None,
                    i18n_message: None,
                    trusted_value_fn: None,
                };
                if let Some(view) = job.view_mut(view_xref) {
                    view.create.push(CreateOp::ExtractedAttribute(extracted));
                }
            }
        }
    }

    // Match TypeScript's buggy condition that ALWAYS allocates an I18nAttributesOp for every template.
    // In TypeScript (ingest.ts line 1570): `if (bindings.some((b) => b?.i18nMessage) !== null)`
    // This is always true because: `Array.some()` returns boolean, and `boolean !== null` is true.
    // This causes TypeScript to allocate an extra xref for EVERY template, which affects the
    // variable counter offset. We need to match this behavior for compatibility.
    let i18n_attrs_xref = job.allocate_xref_id();
    let i18n_attrs_op = CreateOp::I18nAttributes(I18nAttributesOp {
        base: CreateOpBase::default(),
        xref: i18n_attrs_xref,
        handle: I18nSlotHandle::Single(SlotId(0)), // Will be computed during slot allocation
        target: xref,
        configs: Vec::new_in(&allocator),
        i18n_attributes_config: None,
    });

    if let Some(view) = job.view_mut(view_xref) {
        view.create.push(i18n_attrs_op);
    }

    // Ingest children into embedded view - MUST happen AFTER bindings and references processing.
    // This matches Angular's order in ingest.ts lines 376-378:
    //   ingestTemplateBindings(unit, templateOp, tmpl, templateKind);
    //   ingestReferences(templateOp, tmpl);
    //   ingestNodes(childView, tmpl.children);
    for child in children {
        ingest_node(job, xref, child);
    }

    // Add template variables to context_variables.
    // Per TypeScript's ingest.ts lines 380-382:
    // for (const {name, value} of tmpl.variables) {
    //   childView.contextVariables.set(name, value !== '' ? value : '$implicit');
    // }
    // This is critical for child views to properly resolve these variables.
    // NOTE: This happens AFTER children are ingested, matching Angular's order.
    for variable in variables {
        let context_value = if variable.value.is_empty() {
            Ident::from("$implicit")
        } else {
            variable.value.clone()
        };
        if let Some(view) = job.view_mut(xref) {
            view.context_variables.push(ContextVariable {
                name: variable.name.clone(),
                value: context_value,
                xref,
            });
        }
    }

    // NOTE: We do NOT call ingest_variable here.
    // Angular's ingest.ts only sets contextVariables (which we did above).
    // The actual VariableOp with XrefId allocation happens later in generate_variables phase.
    // This matches Angular's XrefId allocation sequence exactly.

    // If this is a plain template and there is an i18n message associated with it, insert i18n start
    // and end ops. For structural directive templates, the i18n ops will be added when ingesting the
    // element/template the directive is placed on.
    // Ported from Angular's ingest.ts lines 384-397
    if let Some((instance_id, metadata)) = i18n_message {
        let i18n_xref = job.allocate_xref_id();

        // Store i18n message metadata keyed by instance_id
        job.i18n_message_metadata.insert(instance_id, metadata);

        // Create I18nStartOp and insert after the head of the child view's create list
        let i18n_start = I18nStartOp {
            base: CreateOpBase { source_span: Some(template_start_span), ..Default::default() },
            xref: i18n_xref,
            slot: None,
            context: None,              // Will be set by create_i18n_contexts phase
            message: Some(instance_id), // Instance ID for metadata lookup
            i18n_placeholder: None,     // Root i18n block has no placeholder
            sub_template_index: None,   // Will be set by propagate_i18n_blocks phase
            root: None,                 // Root i18n block has no root
            message_index: None,        // Will be set by i18n_const_collection phase
        };

        // Create I18nEndOp and insert before the tail of the child view's create list
        let i18n_end = I18nEndOp {
            base: CreateOpBase {
                source_span: template_end_span.or(Some(template_start_span)),
                ..Default::default()
            },
            xref: i18n_xref,
        };

        // Insert the ops into the child view's create list.
        // TypeScript uses OpList.insertAfter(head) and OpList.insertBefore(tail),
        // but Angular's OpList has sentinel nodes at head/tail, so insertAfter(head)
        // means "insert as first real element" and insertBefore(tail) means "insert
        // as last real element". Our OpList doesn't have sentinels, so we use
        // push_front for I18nStart (first element) and push for I18nEnd (last element).
        if let Some(view) = job.view_mut(xref) {
            view.create.push_front(CreateOp::I18nStart(i18n_start));
            view.create.push(CreateOp::I18nEnd(i18n_end));
        }
    }
}

/// Angular's `createTemplateBinding` turns a dynamic attribute, class or style binding on a
/// plain `<ng-template>` into a property binding.
///
/// The security context is set the way Angular's binding parser sets it, since a property
/// binding uses it: a style binding is `STYLE` and a class binding is `NONE`.
fn ng_template_binding_as_property(mut input: R3BoundAttribute<'_>) -> R3BoundAttribute<'_> {
    use crate::ast::expression::BindingType;
    match input.binding_type {
        BindingType::Attribute => {}
        BindingType::Class => input.security_context = SecurityContext::None,
        BindingType::Style => input.security_context = SecurityContext::Style,
        _ => return input,
    }
    input.binding_type = BindingType::Property;
    input
}

/// Ingests ng-content.
///
/// For each attribute on the ng-content element, creates a BindingOp with
/// BindingKind::Attribute. These are later extracted and serialized into
/// the attributes array that is passed to the projection instruction.
///
/// Ported from Angular's `ingestContent` in `ingest.ts` (lines 403-451).
fn ingest_content<'a>(
    job: &mut ComponentCompilationJob<'a>,
    view_xref: XrefId,
    content: R3Content<'a>,
) {
    let allocator = job.allocator;

    if matches!(&content.i18n, Some(I18nMeta::Message(_))) {
        job.emit_error("Unhandled i18n metadata type for element: Message");
    }

    // Handle fallback content if ng-content has meaningful children.
    // Ported from Angular's ingestContent (lines 408-422 in ingest.ts):
    // Don't capture default content that's only made up of empty text nodes and comments.
    // Note that we process the default content before the projection in order to match the
    // insertion order at runtime.
    let has_non_trivial_children = content.children.iter().any(|child| {
        match child {
            // Comments don't count as non-trivial
            R3Node::Comment(_) => false,
            // Empty or whitespace-only text doesn't count
            R3Node::Text(text) => !text.value.trim().is_empty(),
            // Everything else counts as non-trivial
            _ => true,
        }
    });

    let fallback = if has_non_trivial_children {
        let fallback_xref = job.allocate_view(Some(view_xref));
        // Ingest all children into the fallback view
        for child in content.children {
            ingest_node(job, fallback_xref, child);
        }
        Some(fallback_xref)
    } else {
        None
    };

    // After the fallback content, as the names of generated variables contain the ids.
    let xref = job.allocate_xref_id();

    // Angular: createProjectionOp(id, content.selector, content.i18n, ...)
    let i18n_placeholder = match &content.i18n {
        Some(I18nMeta::Node(I18nNode::TagPlaceholder(tag))) => Some(I18nPlaceholder::new(
            tag.start_name,
            if tag.is_void { None } else { Some(tag.close_name) },
        )),
        _ => None,
    };

    let op = CreateOp::Projection(ProjectionOp {
        base: CreateOpBase { source_span: Some(content.source_span), ..Default::default() },
        xref,
        slot: None,
        projection_slot_index: 0, // Will be set during projection phase
        i18n_placeholder,
        selector: Some(content.selector.clone()),
        fallback,
        fallback_i18n_placeholder: None,
        attributes: None, // Set by const_collection phase
    });

    // Create BindingOps for each attribute on ng-content
    // Ported from Angular's ingestContent (lines 432-449 in ingest.ts):
    //   for (const attr of content.attributes) {
    //     unit.update.push(ir.createBindingOp(...));
    //   }
    let mut binding_ops: std::vec::Vec<UpdateOp<'a>> = std::vec::Vec::new();
    for attr in content.attributes {
        // `domSchema.securityContext(content.name, attr.name, true)`; `content.name`
        // is always `ng-content`.
        let security_context = crate::schema::get_security_context_for(
            "ng-content",
            attr.name.as_str(),
            job.angular_version,
        );
        // Create a string literal expression for the attribute value
        let value_expr = create_string_literal_atom(allocator, attr.value);
        let binding_op = UpdateOp::Binding(BindingOp {
            base: UpdateOpBase { source_span: Some(attr.source_span), ..Default::default() },
            target: xref,
            kind: BindingKind::Attribute,
            name: attr.name,
            expression: Box::new_in(value_expr, &allocator),
            unit: None,
            security_context,
            // ngtsc passes the message of `i18n-title` here and writes `["title", i18n_0]`, but
            // `i18n_0` is a variable of the function of `consts`: a ReferenceError when the file is
            // loaded. The attribute keeps its text instead.
            i18n_message: None,
            is_text_attribute: true, // Static attributes are always text attributes
        });
        binding_ops.push(binding_op);
    }

    if let Some(view) = job.view_mut(view_xref) {
        view.create.push(op);
        // Add binding ops to the update list
        for binding_op in binding_ops {
            view.update.push(binding_op);
        }
    }
}

/// Ingests an @if block.
///
/// Creates one CREATE op per branch (ConditionalOp for first, ConditionalBranchCreateOp for rest)
/// and one UPDATE op (ConditionalUpdateOp) containing all conditions.
///
/// Ported from Angular's `ingestIfBlock` in `ingest.ts`.
fn ingest_if_block<'a>(
    job: &mut ComponentCompilationJob<'a>,
    view_xref: XrefId,
    if_block: R3IfBlock<'a>,
) {
    let allocator = job.allocator;

    let mut first_xref: Option<XrefId> = None;
    let mut conditions: Vec<'a, ConditionalCaseExpr<'a>> = Vec::new_in(&allocator);
    let mut create_ops: std::vec::Vec<CreateOp<'a>> = std::vec::Vec::new();

    for (i, branch) in if_block.branches.into_iter().enumerate() {
        // Allocate a new view for this branch
        let branch_view_xref = job.allocate_view(Some(view_xref));

        // Handle expression alias for the view's context variables.
        // Per Angular's ingest.ts line 527-528: use CTX_REF instead of $implicit.
        // This makes the alias resolve to `ctx` directly, not `ctx.$implicit`.
        if let Some(ref alias) = branch.expression_alias {
            if let Some(view) = job.view_mut(branch_view_xref) {
                view.context_variables.push(ContextVariable {
                    name: alias.name.clone(),
                    value: Ident::from(CTX_REF),
                    xref: branch_view_xref,
                });
            }
        }

        // Extract i18n placeholder metadata from the branch.
        // Angular throws for unexpected types; we return early to avoid emitting broken IR.
        let i18n_placeholder = match convert_i18n_meta_to_placeholder(
            branch.i18n,
            &mut job.diagnostics,
            branch.source_span,
            "@if",
        ) {
            Ok(placeholder) => placeholder,
            Err(()) => return,
        };

        // Infer tag name from single root element for content projection
        let tag_name =
            ingest_control_flow_insertion_point(job, view_xref, branch_view_xref, &branch.children);

        // Tag name is passed directly for content projection;
        // ingest_control_flow_insertion_point strips the namespace on 22.2.2+
        // (angular/angular@0244a1cb3).
        let tag = tag_name.clone();

        // fn_name_suffix is hardcoded to "Conditional" without namespace prefix
        // This matches Angular's ingestIfBlock which passes 'Conditional' directly
        let fn_name_suffix = Ident::from("Conditional");

        // Create the appropriate CREATE op
        // Namespace is always HTML for control flow blocks, matching Angular's hardcoded ir.Namespace.HTML
        let create_op = if i == 0 {
            // First branch uses ConditionalOp (ConditionalCreate)
            CreateOp::Conditional(ConditionalOp {
                base: CreateOpBase {
                    source_span: Some(branch.start_source_span),
                    ..Default::default()
                },
                xref: branch_view_xref,
                slot: None,
                namespace: Namespace::Html,
                template_kind: TemplateKind::Block,
                fn_name_suffix: fn_name_suffix.clone(),
                tag: tag.clone(),
                decls: None,
                vars: None,
                local_refs: Vec::new_in(&allocator),
                local_refs_index: None, // Set by local_refs phase
                i18n_placeholder,
                attributes: None,
                non_bindable: false,
            })
        } else {
            // Subsequent branches use ConditionalBranchCreateOp
            CreateOp::ConditionalBranch(ConditionalBranchCreateOp {
                base: CreateOpBase {
                    source_span: Some(branch.start_source_span),
                    ..Default::default()
                },
                xref: branch_view_xref,
                slot: None,
                namespace: Namespace::Html,
                template_kind: TemplateKind::Block,
                fn_name_suffix: fn_name_suffix.clone(),
                tag: tag.clone(),
                decls: None,
                vars: None,
                local_refs: Vec::new_in(&allocator),
                local_refs_index: None, // Set by local_refs phase
                i18n_placeholder,
                attributes: None,
                non_bindable: false,
            })
        };

        create_ops.push(create_op);

        // Track the first branch's xref for the update op
        if first_xref.is_none() {
            first_xref = Some(branch_view_xref);
        }

        // Convert the branch condition expression (None for @else)
        // convert_ast_to_ir returns Box<IrExpression>, so we don't need to wrap it again
        let case_expr = branch.expression.map(|expr| convert_ast_to_ir(job, expr, None));

        // Build the ConditionalCaseExpr for this branch
        let conditional_case = ConditionalCaseExpr {
            expr: case_expr,
            target: branch_view_xref,
            target_slot: SlotHandle::new(),
            alias: branch.expression_alias.map(|v| v.name),
            source_span: Some(branch.source_span),
        };
        conditions.push(conditional_case);

        // Ingest branch children into the branch view
        for child in branch.children {
            ingest_node(job, branch_view_xref, child);
        }
    }

    // Push all create ops to the view
    if let Some(view) = job.view_mut(view_xref) {
        for op in create_ops {
            view.create.push(op);
        }
    }

    // Create the update op with all conditions
    // For @if blocks, test is None (the conditions contain the test expressions)
    if let Some(target) = first_xref {
        let update_op = UpdateOp::Conditional(ConditionalUpdateOp {
            base: UpdateOpBase { source_span: Some(if_block.source_span), ..Default::default() },
            target,
            test: None, // @if has no separate test expression (unlike @switch)
            conditions,
            processed: None,
            context_value: None,
        });

        if let Some(view) = job.view_mut(view_xref) {
            view.update.push(update_op);
        }
    }
}

/// Ingests a `@boundary` block and its `@error` blocks.
///
/// The boundary takes a slot of its own (`ɵɵboundaryCreate`). The main content becomes a
/// "Primary" conditional branch view and each `@error` block an "Error" branch view, all
/// chained as `ɵɵconditionalBranchCreate`. A `BoundaryUpdateOp` picks the branch to show.
///
/// Ported from Angular's `ingestBoundaryBlock` in `ingest.ts`.
fn ingest_boundary_block<'a>(
    job: &mut ComponentCompilationJob<'a>,
    view_xref: XrefId,
    boundary_block: R3BoundaryBlock<'a>,
) {
    let allocator = job.allocator;

    // The primary view is allocated first, then the boundary op gets its own xref.
    let primary_xref = job.allocate_view(Some(view_xref));
    let primary_tag =
        ingest_control_flow_insertion_point(job, view_xref, primary_xref, &boundary_block.children);
    let boundary_xref = job.allocate_xref_id();

    let mut create_ops: std::vec::Vec<CreateOp<'a>> = std::vec::Vec::new();
    create_ops.push(CreateOp::BoundaryCreate(BoundaryCreateOp {
        base: CreateOpBase {
            source_span: Some(boundary_block.start_source_span),
            ..Default::default()
        },
        xref: boundary_xref,
        slot: None,
    }));
    create_ops.push(CreateOp::ConditionalBranch(ConditionalBranchCreateOp {
        base: CreateOpBase {
            source_span: Some(boundary_block.start_source_span),
            ..Default::default()
        },
        xref: primary_xref,
        slot: None,
        namespace: Namespace::Html,
        template_kind: TemplateKind::Block,
        fn_name_suffix: Ident::from("Primary"),
        tag: primary_tag,
        decls: None,
        vars: None,
        local_refs: Vec::new_in(&allocator),
        local_refs_index: None,
        i18n_placeholder: None,
        attributes: None,
        non_bindable: false,
    }));

    let mut conditions: Vec<'a, ConditionalCaseExpr<'a>> = Vec::new_in(&allocator);
    for error_block in boundary_block.error_blocks {
        let error_xref = job.allocate_view(Some(view_xref));

        let mut error_variable_names = Vec::new_in(&allocator);
        for variable in &error_block.context_variables {
            if variable.value.as_str() == "$error" {
                error_variable_names.push(variable.name);
            }
        }
        create_ops.push(CreateOp::BoundaryErrorCreate(BoundaryErrorCreateOp {
            base: CreateOpBase {
                source_span: Some(error_block.start_source_span),
                ..Default::default()
            },
            xref: error_xref,
            slot: None,
            fn_name_suffix: Ident::from("Error"),
            decls: None,
            vars: None,
            boundary_xref,
            error_variable_names,
        }));

        let case_expr = error_block.expression.map(|expr| convert_ast_to_ir(job, expr, None));
        conditions.push(ConditionalCaseExpr {
            expr: case_expr,
            target: error_xref,
            target_slot: SlotHandle::new(),
            alias: None,
            source_span: Some(error_block.source_span),
        });

        // `$error`, `$reset` and their aliases read the error view's context.
        if let Some(view) = job.view_mut(error_xref) {
            for variable in &error_block.context_variables {
                let context = IrExpression::Context(Box::new_in(
                    ContextExpr { view: error_xref, source_span: None },
                    &allocator,
                ));
                let expression = IrExpression::ResolvedPropertyRead(Box::new_in(
                    ResolvedPropertyReadExpr {
                        receiver: Box::new_in(context, &allocator),
                        name: variable.value,
                        optional: false,
                        source_span: None,
                    },
                    &allocator,
                ));
                view.aliases.push(AliasVariable { identifier: variable.name, expression });
            }
        }

        for child in error_block.children {
            ingest_node(job, error_xref, child);
        }
    }

    for child in boundary_block.children {
        ingest_node(job, primary_xref, child);
    }

    if let Some(view) = job.view_mut(view_xref) {
        for op in create_ops {
            view.create.push(op);
        }
        view.update.push(UpdateOp::Boundary(BoundaryUpdateOp {
            base: UpdateOpBase {
                source_span: Some(boundary_block.source_span),
                ..Default::default()
            },
            target: boundary_xref,
            target_slot: None,
            guarded: ConditionalCaseExpr {
                expr: None,
                target: primary_xref,
                target_slot: SlotHandle::new(),
                alias: None,
                source_span: None,
            },
            conditions,
            processed: None,
        }));
    }
}

/// Ingests a @for block.
///
/// This function follows the Angular template pipeline's ingestion pattern for @for blocks.
/// It creates unique index/count variable names for nested loop disambiguation, sets up
/// context variables and aliases for the repeater view, and creates the IR operations.
///
/// Ported from Angular's `ingestForBlock` in `ingest.ts`.
fn ingest_for_block<'a>(
    job: &mut ComponentCompilationJob<'a>,
    view_xref: XrefId,
    for_block: R3ForLoopBlock<'a>,
) {
    let allocator = job.allocator;

    // Create embedded view for loop body.
    // Note: Unlike some other ops, we do NOT allocate a separate xref for the RepeaterCreate op.
    // The RepeaterCreate's xref IS the body view's xref, matching TypeScript's behavior where
    // createRepeaterCreateOp takes primaryView (the body view) and uses it as the op's xref.
    // This is important for correct variable naming (e.g., ɵ$index_N uses the body view's xref).
    let body_xref = job.allocate_view(Some(view_xref));

    // Create unique names for $index and $count that are suffixed with the view xref
    // to disambiguate nested @for loops. This matches Angular's TemplateDefinitionBuilder pattern.
    let index_name: Ident<'a> = {
        let s = allocator.alloc_str(&format!("ɵ$index_{}", body_xref.0));
        Ident::from(s)
    };
    let count_name: Ident<'a> = {
        let s = allocator.alloc_str(&format!("ɵ$count_{}", body_xref.0));
        Ident::from(s)
    };

    // Collect context variables and aliases for the body view
    let mut context_variables: Vec<'a, ContextVariable<'a>> = Vec::new_in(&allocator);
    let mut aliases: Vec<'a, AliasVariable<'a>> = Vec::new_in(&allocator);

    // Add the item variable (maps to $implicit in the context)
    context_variables.push(ContextVariable {
        name: for_block.item.name.clone(),
        value: Ident::from("$implicit"),
        xref: body_xref,
    });

    // Build var_names for the repeater, tracking user-defined aliases
    #[allow(clippy::needless_update)]
    let mut var_names = RepeaterVarNames {
        item: Some(for_block.item.name.clone()),
        count: None,
        index: oxc_allocator::Vec::new_in(&allocator),
        first: None,
        last: None,
        even: None,
        odd: None,
    };

    // Process context variables from the for block.
    // Following TypeScript's ingest.ts lines 931-946, we:
    // 1. First pass: collect all names that reference $index (for indexVarNames)
    // 2. Main logic: if name === '$index', add context variables; else create alias
    //
    // The key distinction is based on var.name, NOT var.value:
    // - {name: '$index', value: '$index'} -> add to contextVariables
    // - {name: 'i', value: '$index'} -> create an alias with expression referencing ɵ$index_N

    // First pass: collect index var names (all names that reference $index by value)
    // This is used for track expression variable replacement
    for var in for_block.context_variables.iter() {
        if var.value.as_str() == "$index" {
            var_names.index.push(var.name.clone());
        }
    }

    // Main pass: process each context variable based on its NAME (not value)
    for var in for_block.context_variables.iter() {
        match var.name.as_str() {
            "$index" => {
                // This is the implicit $index variable (name and value are both $index)
                // Add both $index and the unique indexed name to context
                context_variables.push(ContextVariable {
                    name: Ident::from("$index"),
                    value: var.value.clone(),
                    xref: body_xref,
                });
                context_variables.push(ContextVariable {
                    name: index_name.clone(),
                    value: var.value.clone(),
                    xref: body_xref,
                });
            }
            "$count" => {
                // This is the implicit $count variable (name and value are both $count)
                // Add both $count and the unique counted name to context
                context_variables.push(ContextVariable {
                    name: Ident::from("$count"),
                    value: var.value.clone(),
                    xref: body_xref,
                });
                context_variables.push(ContextVariable {
                    name: count_name.clone(),
                    value: var.value.clone(),
                    xref: body_xref,
                });
            }
            _ => {
                // User-defined alias (e.g., 'let i = $index', 'let isFirst = $first')
                // Create an alias with the appropriate expression.
                // Angular throws for unknown variables; we return early to avoid
                // emitting broken IR.
                let expression = match get_computed_for_loop_variable_expression(
                    &allocator,
                    var.value.as_str(),
                    &index_name,
                    &count_name,
                    &mut job.diagnostics,
                ) {
                    Ok(expr) => expr,
                    Err(()) => return,
                };
                aliases.push(AliasVariable { identifier: var.name.clone(), expression });

                // Track in var_names for track expression variable replacement
                match var.value.as_str() {
                    "$first" => var_names.first = Some(var.name.clone()),
                    "$last" => var_names.last = Some(var.name.clone()),
                    "$even" => var_names.even = Some(var.name.clone()),
                    "$odd" => var_names.odd = Some(var.name.clone()),
                    "$count" => var_names.count = Some(var.name.clone()),
                    // $index is already tracked in the first pass
                    _ => {}
                }
            }
        }
    }

    // Apply context variables and aliases to the body view
    if let Some(body_view) = job.view_mut(body_xref) {
        body_view.context_variables = context_variables;
        body_view.aliases = aliases;
    }

    // Infer tag name from single root element for content projection (body)
    let tag = ingest_control_flow_insertion_point(job, view_xref, body_xref, &for_block.children);

    // Ingest loop children
    for child in for_block.children {
        ingest_node(job, body_xref, child);
    }

    // Handle @empty block if present
    let (empty_view, empty_tag, empty_i18n_placeholder) = if let Some(empty) = for_block.empty {
        let empty_xref = job.allocate_view(Some(view_xref));
        // Infer tag name from single root element for content projection (@empty)
        let empty_tag =
            ingest_control_flow_insertion_point(job, view_xref, empty_xref, &empty.children);

        // Extract i18n placeholder from @empty block if present.
        // Per Angular's ingest.ts lines 970-974, only BlockPlaceholder is valid for @empty.
        // Angular throws for unexpected types; we return early to avoid emitting broken IR.
        let empty_i18n_placeholder = match convert_i18n_meta_to_placeholder(
            empty.i18n,
            &mut job.diagnostics,
            empty.source_span,
            "@empty",
        ) {
            Ok(placeholder) => placeholder,
            Err(()) => return,
        };

        for child in empty.children {
            ingest_node(job, empty_xref, child);
        }
        (Some(empty_xref), empty_tag, empty_i18n_placeholder)
    } else {
        (None, None, None)
    };

    // Extract i18n placeholder from @for block if present.
    // Per Angular's ingest.ts lines 967-969, only BlockPlaceholder is valid for @for.
    // Angular throws for unexpected types; we return early to avoid emitting broken IR.
    let i18n_placeholder = match convert_i18n_meta_to_placeholder(
        for_block.i18n,
        &mut job.diagnostics,
        for_block.source_span,
        "@for",
    ) {
        Ok(placeholder) => placeholder,
        Err(()) => return,
    };

    // Convert the track expression from the for block.
    // ASTWithSource wraps the expression, so we extract the inner ast.
    // Angular takes both expressions of the block to start where the block does.
    let expression_span = |source: Option<Ident<'_>>| {
        let len = source.map_or(0, |source| source.len() as u32);
        Some(Span::sized(for_block.source_span.start, len))
    };
    // Without one, which is an error, Angular tracks the index.
    let track = match for_block.track_by {
        Some(track_by) => {
            let track_span = expression_span(track_by.source);
            convert_ast_to_ir(job, track_by.ast, track_span)
        }
        None => {
            let index = ReadVarExpr { name: Ident::from("$index"), source_span: None };
            let index = OutputExpression::ReadVar(Box::new_in(index, &job.allocator));
            Box::new_in(
                IrExpression::OutputExpr(Box::new_in(index, &job.allocator)),
                &job.allocator,
            )
        }
    };

    let op = CreateOp::RepeaterCreate(RepeaterCreateOp {
        base: CreateOpBase { source_span: Some(for_block.source_span), ..Default::default() },
        xref: body_xref,
        body_view: body_xref,
        slot: None,
        track,
        track_fn_name: None,
        track_by_ops: None,
        uses_component_instance: false,
        empty_view,
        empty_slot: None,
        empty_decl_count: None,
        empty_var_count: None,
        decls: None,
        vars: None,
        var_names,
        tag,
        attributes: None,
        empty_tag,
        empty_attributes: None,
        i18n_placeholder,
        empty_i18n_placeholder,
    });

    if let Some(view) = job.view_mut(view_xref) {
        view.create.push(op);
    }

    // Create the update operation for the repeater
    // This emits ɵɵrepeater(collection) in the update phase
    let collection_span = expression_span(for_block.expression.source);
    let collection = convert_ast_to_ir(job, for_block.expression.ast, collection_span);
    let update_op = UpdateOp::Repeater(RepeaterOp {
        base: UpdateOpBase { source_span: Some(for_block.source_span), ..Default::default() },
        target: body_xref,
        target_slot: SlotId(0), // Will be set during slot allocation
        collection,
    });
    if let Some(view) = job.view_mut(view_xref) {
        view.update.push(update_op);
    }
}

/// Creates a computed expression for @for loop variables.
///
/// Ported from Angular's `getComputedForLoopVariableExpression` in `ingest.ts`.
/// Returns `Ok(expression)` for known loop variables, or `Err(())` for unknown
/// variables (matching Angular's throw behavior). A diagnostic is pushed on error.
fn get_computed_for_loop_variable_expression<'a>(
    allocator: &'a Allocator,
    value: &str,
    index_name: &Ident<'a>,
    count_name: &Ident<'a>,
    diagnostics: &mut std::vec::Vec<OxcDiagnostic>,
) -> Result<IrExpression<'a>, ()> {
    match value {
        "$index" => {
            // Return LexicalRead of the index variable
            Ok(IrExpression::LexicalRead(Box::new_in(
                LexicalReadExpr { name: index_name.clone(), source_span: None },
                &allocator,
            )))
        }
        "$count" => {
            // Return LexicalRead of the count variable
            Ok(IrExpression::LexicalRead(Box::new_in(
                LexicalReadExpr { name: count_name.clone(), source_span: None },
                &allocator,
            )))
        }
        "$first" => {
            // $index === 0
            Ok(create_binary_identical(
                &allocator,
                create_lexical_read(allocator, index_name),
                create_number_literal(allocator, 0.0),
            ))
        }
        "$last" => {
            // $index === $count - 1
            Ok(create_binary_identical(
                &allocator,
                create_lexical_read(allocator, index_name),
                create_binary_minus(
                    &allocator,
                    create_lexical_read(allocator, count_name),
                    create_number_literal(allocator, 1.0),
                ),
            ))
        }
        "$even" => {
            // $index % 2 === 0
            Ok(create_binary_identical(
                &allocator,
                create_binary_modulo(
                    &allocator,
                    create_lexical_read(allocator, index_name),
                    create_number_literal(allocator, 2.0),
                ),
                create_number_literal(allocator, 0.0),
            ))
        }
        "$odd" => {
            // $index % 2 !== 0
            Ok(create_binary_not_identical(
                &allocator,
                create_binary_modulo(
                    &allocator,
                    create_lexical_read(allocator, index_name),
                    create_number_literal(allocator, 2.0),
                ),
                create_number_literal(allocator, 0.0),
            ))
        }
        _ => {
            // Angular throws: "AssertionError: unknown @for loop variable ${variable.value}"
            // This should not happen if the parser correctly validates loop variables.
            // We report a diagnostic and return Err to stop ingestion of this block,
            // matching Angular's fail-fast behavior.
            diagnostics.push(OxcDiagnostic::error(format!(
                "AssertionError: unknown @for loop variable {value}"
            )));
            Err(())
        }
    }
}

/// Helper: create a LexicalRead expression
fn create_lexical_read<'a>(allocator: &'a Allocator, name: &Ident<'a>) -> IrExpression<'a> {
    IrExpression::LexicalRead(Box::new_in(
        LexicalReadExpr { name: name.clone(), source_span: None },
        &allocator,
    ))
}

/// Helper: create a number literal as an AST expression wrapped in IR
fn create_number_literal<'a>(allocator: &'a Allocator, value: f64) -> IrExpression<'a> {
    use crate::ast::expression::{AbsoluteSourceSpan, LiteralPrimitive, LiteralValue, ParseSpan};

    IrExpression::Ast(Box::new_in(
        crate::ast::expression::AngularExpression::LiteralPrimitive(Box::new_in(
            LiteralPrimitive {
                value: LiteralValue::Number(value),
                span: ParseSpan::new(0, 0),
                source_span: AbsoluteSourceSpan::new(0, 0),
            },
            &allocator,
        )),
        &allocator,
    ))
}

/// Helper: create a string literal as an AST expression wrapped in IR
fn create_string_literal_atom<'a>(allocator: &'a Allocator, value: Ident<'a>) -> IrExpression<'a> {
    use crate::ast::expression::{AbsoluteSourceSpan, LiteralPrimitive, LiteralValue, ParseSpan};

    IrExpression::Ast(Box::new_in(
        crate::ast::expression::AngularExpression::LiteralPrimitive(Box::new_in(
            LiteralPrimitive {
                value: LiteralValue::String(value),
                span: ParseSpan::new(0, 0),
                source_span: AbsoluteSourceSpan::new(0, 0),
            },
            &allocator,
        )),
        &allocator,
    ))
}

/// Helper: create a binary identical (===) expression
fn create_binary_identical<'a>(
    allocator: &'a Allocator,
    lhs: IrExpression<'a>,
    rhs: IrExpression<'a>,
) -> IrExpression<'a> {
    IrExpression::Binary(Box::new_in(
        BinaryExpr {
            operator: IrBinaryOperator::Identical,
            lhs: Box::new_in(lhs, &allocator),
            rhs: Box::new_in(rhs, &allocator),
            source_span: None,
        },
        &allocator,
    ))
}

/// Helper: create a binary not identical (!==) expression
fn create_binary_not_identical<'a>(
    allocator: &'a Allocator,
    lhs: IrExpression<'a>,
    rhs: IrExpression<'a>,
) -> IrExpression<'a> {
    IrExpression::Binary(Box::new_in(
        BinaryExpr {
            operator: IrBinaryOperator::NotIdentical,
            lhs: Box::new_in(lhs, &allocator),
            rhs: Box::new_in(rhs, &allocator),
            source_span: None,
        },
        &allocator,
    ))
}

/// Helper: create a binary minus (-) expression
fn create_binary_minus<'a>(
    allocator: &'a Allocator,
    lhs: IrExpression<'a>,
    rhs: IrExpression<'a>,
) -> IrExpression<'a> {
    IrExpression::Binary(Box::new_in(
        BinaryExpr {
            operator: IrBinaryOperator::Minus,
            lhs: Box::new_in(lhs, &allocator),
            rhs: Box::new_in(rhs, &allocator),
            source_span: None,
        },
        &allocator,
    ))
}

/// Helper: create a binary modulo (%) expression
fn create_binary_modulo<'a>(
    allocator: &'a Allocator,
    lhs: IrExpression<'a>,
    rhs: IrExpression<'a>,
) -> IrExpression<'a> {
    IrExpression::Binary(Box::new_in(
        BinaryExpr {
            operator: IrBinaryOperator::Modulo,
            lhs: Box::new_in(lhs, &allocator),
            rhs: Box::new_in(rhs, &allocator),
            source_span: None,
        },
        &allocator,
    ))
}

/// Ingests a @switch block.
///
/// Creates one CREATE op per case (ConditionalOp for first, ConditionalBranchCreateOp for rest)
/// and one UPDATE op (ConditionalUpdateOp) containing all conditions.
///
/// Angular's `ingestSwitchBlock` in `ingest.ts` iterates groups in source order, but the
/// `generateConditionalExpressions` phase later splices `@default` out and uses it as the
/// ternary fallback. Because the Rust pipeline's conditional codegen expects `@default` last,
/// we reorder here so that slot allocation, function naming, and the conditional expression
/// all match Angular's compiled output.
///
/// Ported from Angular's `ingestSwitchBlock` in `ingest.ts`.
fn ingest_switch_block<'a>(
    job: &mut ComponentCompilationJob<'a>,
    view_xref: XrefId,
    switch_block: R3SwitchBlock<'a>,
) {
    // Don't ingest empty switches since they won't render anything
    if switch_block.groups.is_empty() {
        return;
    }

    let allocator = job.allocator;

    // Convert the main switch expression as the test
    let test = convert_ast_to_ir(job, switch_block.expression, None);

    // Iterate groups in source order, matching Angular TS's ingestSwitchBlock.
    // The downstream generate_conditional_expressions phase handles @default at
    // any position by splicing it out as the ternary fallback base.
    let mut first_xref: Option<XrefId> = None;
    let mut conditions: Vec<'a, ConditionalCaseExpr<'a>> = Vec::new_in(&allocator);
    let mut create_ops: std::vec::Vec<CreateOp<'a>> = std::vec::Vec::new();

    for (i, group) in switch_block.groups.into_iter().enumerate() {
        // Allocate a new view for this group
        let group_view_xref = job.allocate_view(Some(view_xref));

        // Extract i18n placeholder metadata from the group.
        // Angular throws for unexpected types; we return early to avoid emitting broken IR.
        let i18n_placeholder = match convert_i18n_meta_to_placeholder(
            group.i18n,
            &mut job.diagnostics,
            group.source_span,
            "@switch",
        ) {
            Ok(placeholder) => placeholder,
            Err(()) => return,
        };

        // Infer tag name from single root element for content projection
        let tag_name =
            ingest_control_flow_insertion_point(job, view_xref, group_view_xref, &group.children);

        // Tag name is passed directly for content projection;
        // ingest_control_flow_insertion_point strips the namespace on 22.2.2+
        // (angular/angular@0244a1cb3).
        let tag = tag_name.clone();

        // fn_name_suffix is hardcoded to "Case" without namespace prefix
        // This matches Angular's ingestSwitchBlock which passes 'Case' directly
        let fn_name_suffix = Ident::from("Case");

        // Create the appropriate CREATE op
        // Namespace is always HTML for control flow blocks, matching Angular's hardcoded ir.Namespace.HTML
        let create_op = if i == 0 {
            // First group uses ConditionalOp (ConditionalCreate)
            CreateOp::Conditional(ConditionalOp {
                base: CreateOpBase {
                    source_span: Some(group.start_source_span),
                    ..Default::default()
                },
                xref: group_view_xref,
                slot: None,
                namespace: Namespace::Html,
                template_kind: TemplateKind::Block,
                fn_name_suffix: fn_name_suffix.clone(),
                tag: tag.clone(),
                decls: None,
                vars: None,
                local_refs: Vec::new_in(&allocator),
                local_refs_index: None, // Set by local_refs phase
                i18n_placeholder,
                attributes: None,
                non_bindable: false,
            })
        } else {
            // Subsequent groups use ConditionalBranchCreateOp
            CreateOp::ConditionalBranch(ConditionalBranchCreateOp {
                base: CreateOpBase {
                    source_span: Some(group.start_source_span),
                    ..Default::default()
                },
                xref: group_view_xref,
                slot: None,
                namespace: Namespace::Html,
                template_kind: TemplateKind::Block,
                fn_name_suffix: fn_name_suffix.clone(),
                tag: tag.clone(),
                decls: None,
                vars: None,
                local_refs: Vec::new_in(&allocator),
                local_refs_index: None, // Set by local_refs phase
                i18n_placeholder,
                attributes: None,
                non_bindable: false,
            })
        };

        create_ops.push(create_op);

        // Track the first group's xref for the update op
        if first_xref.is_none() {
            first_xref = Some(group_view_xref);
        }

        // Process each case in the group - all cases in a group map to the same view
        for switch_case in group.cases {
            // Convert the case expression (None for @default)
            let case_expr = switch_case
                .expression
                .map(|expr| convert_ast_to_ir(job, expr, Some(switch_block.start_source_span)));

            // Build the ConditionalCaseExpr for this case
            let conditional_case = ConditionalCaseExpr {
                expr: case_expr,
                target: group_view_xref,
                target_slot: SlotHandle::new(),
                alias: None, // @switch cases don't have aliases
                source_span: Some(switch_case.source_span),
            };
            conditions.push(conditional_case);
        }

        // Ingest group children into the group view
        for child in group.children {
            ingest_node(job, group_view_xref, child);
        }
    }

    // Push all create ops to the view
    if let Some(view) = job.view_mut(view_xref) {
        for op in create_ops {
            view.create.push(op);
        }
    }

    // Create the update op with all conditions
    // For @switch blocks, test is the switch expression
    if let Some(target) = first_xref {
        let update_op = UpdateOp::Conditional(ConditionalUpdateOp {
            base: UpdateOpBase {
                source_span: Some(switch_block.source_span),
                ..Default::default()
            },
            target,
            test: Some(test), // test is already Box<IrExpression> from convert_ast_to_ir
            conditions,
            processed: None,
            context_value: None,
        });

        if let Some(view) = job.view_mut(view_xref) {
            view.update.push(update_op);
        }
    }
}

/// Creates a defer child view with its TemplateOp.
///
/// This is the Rust port of Angular's `ingestDeferView()` function.
/// It creates an embedded view for the defer block content (main, loading, placeholder, error),
/// ingests the children into that view, creates a TemplateOp with the appropriate
/// `Defer{suffix}` function name suffix, and pushes the TemplateOp to the parent view.
///
/// Returns the TemplateOp's xref if children exist, None otherwise.
/// Note: In Angular, TemplateOp.xref IS the embedded view's xref. We follow this pattern
/// so that DeferOp.placeholder_view etc. can be used both for slot resolution (via TemplateOp.xref)
/// and for target resolution (by looking up the view by xref).
fn ingest_defer_view<'a>(
    job: &mut ComponentCompilationJob<'a>,
    parent_xref: XrefId,
    suffix: &str,
    i18n: Option<I18nMeta<'a>>,
    children: Option<Vec<'a, R3Node<'a>>>,
    source_span: Option<oxc_span::Span>,
) -> Option<XrefId> {
    let children = children?;

    // Create a secondary view for this defer block content
    let secondary_view = job.allocate_view(Some(parent_xref));

    // Ingest children into the new view
    for child in children {
        ingest_node(job, secondary_view, child);
    }

    // Create a TemplateOp for this view, like Angular does in ingestDeferView.
    // This TemplateOp will be reified to a `ɵɵdomTemplate()` call.
    // IMPORTANT: In Angular, TemplateOp.xref IS the embedded view's xref (secondaryView.xref).
    // We use the same pattern here so that defer_resolve_targets can find elements by view xref.
    let fn_name_suffix = Some(Ident::from(job.allocator.alloc_str(&format!("Defer{suffix}"))));

    // Convert i18n metadata to placeholder, matching Angular's ingestDeferView which passes
    // i18nMeta through to createTemplateOp. This enables propagate_i18n_blocks to wrap the
    // deferred template with i18nStart/i18nEnd when inside an i18n context.
    // Angular throws for unexpected types; we return early to avoid emitting broken IR.
    let i18n_placeholder = match convert_i18n_meta_to_placeholder(
        i18n,
        &mut job.diagnostics,
        source_span.unwrap_or(oxc_span::SPAN),
        "@defer",
    ) {
        Ok(placeholder) => placeholder,
        Err(()) => return None,
    };

    let template_op = CreateOp::Template(TemplateOp {
        base: CreateOpBase { source_span, ..Default::default() },
        xref: secondary_view, // Use view xref as TemplateOp xref, matching Angular
        embedded_view: secondary_view,
        slot: None,
        tag: None,
        namespace: Namespace::Html,
        template_kind: TemplateKind::Block,
        fn_name_suffix,
        block: None,
        decl_count: None,
        vars: None,
        attributes: None,
        local_refs: Vec::new_in(&job.allocator),
        local_refs_index: None,
        i18n_placeholder,
    });

    // Push the TemplateOp to the parent view's create ops
    if let Some(view) = job.view_mut(parent_xref) {
        view.create.push(template_op);
    }

    Some(secondary_view)
}

/// Ingests a @defer block.
fn ingest_defer_block<'a>(
    job: &mut ComponentCompilationJob<'a>,
    view_xref: XrefId,
    defer_block: R3DeferredBlock<'a>,
) {
    let xref = job.allocate_xref_id();

    // Extract timing values, source spans, and i18n metadata before consuming the blocks
    let placeholder_minimum_time = defer_block.placeholder.as_ref().and_then(|p| p.minimum_time);
    let loading_minimum_time = defer_block.loading.as_ref().and_then(|l| l.minimum_time);
    let loading_after_time = defer_block.loading.as_ref().and_then(|l| l.after_time);
    let loading_source_span = defer_block.loading.as_ref().map(|l| l.source_span);
    let placeholder_source_span = defer_block.placeholder.as_ref().map(|p| p.source_span);
    let error_source_span = defer_block.error.as_ref().map(|e| e.source_span);

    // Generate the defer main view and all secondary views using ingest_defer_view.
    // This creates TemplateOps for each, which will be reified to ɵɵdomTemplate() calls.
    let main_template_xref = ingest_defer_view(
        job,
        view_xref,
        "", // Empty suffix for main content - becomes "Defer"
        defer_block.i18n,
        Some(defer_block.children),
        Some(defer_block.source_span),
    );

    // Destructure sub-blocks to extract both children and i18n before consuming
    let (loading_children, loading_i18n) = match defer_block.loading {
        Some(l) => (Some(l.children), l.i18n),
        None => (None, None),
    };
    let loading_template_xref = ingest_defer_view(
        job,
        view_xref,
        "Loading",
        loading_i18n,
        loading_children,
        loading_source_span,
    );

    let (placeholder_children, placeholder_i18n) = match defer_block.placeholder {
        Some(p) => (Some(p.children), p.i18n),
        None => (None, None),
    };
    let placeholder_template_xref = ingest_defer_view(
        job,
        view_xref,
        "Placeholder",
        placeholder_i18n,
        placeholder_children,
        placeholder_source_span,
    );

    let (error_children, error_i18n) = match defer_block.error {
        Some(e) => (Some(e.children), e.i18n),
        None => (None, None),
    };
    let error_template_xref =
        ingest_defer_view(job, view_xref, "Error", error_i18n, error_children, error_source_span);

    // Set own_resolver_fn based on emit mode
    // This matches Angular's ingestDeferBlock behavior (ingest.ts lines 663-672)
    let own_resolver_fn = match &mut job.defer_meta {
        DeferMetadata::PerBlock { blocks } => {
            // In PerBlock mode, look up the resolver from the blocks map using source_span.
            // A block that has nothing to load lazily is not in the map (Angular has `null`
            // for it, and throws for a missing block).
            blocks.remove(&defer_block.source_span).flatten()
        }
        DeferMetadata::PerComponent { .. } => {
            // In PerComponent mode, own_resolver_fn is null
            // The shared all_deferrable_deps_fn is used instead
            None
        }
    };

    // In PerComponent mode, all defer blocks share the same allDeferrableDepsFn reference.
    // We clone it so each defer block gets its own copy (matching TypeScript's behavior
    // where ReadVarExpr is shared by reference).
    let resolver_fn = job.all_deferrable_deps_fn.as_ref().map(|expr| expr.clone_in(job.allocator));

    // Calculate flags based on whether hydrate triggers exist.
    // Matches Angular's calcDeferBlockFlags function in ingest.ts
    let has_flags = job.angular_version.is_none_or(|v| v.flags_hydrated_defer_blocks());
    let flags = if has_flags && defer_block.hydrate_triggers.has_any() {
        Some(TDeferDetailsFlags::HAS_HYDRATE_TRIGGERS.bits())
    } else {
        None
    };

    // Create the DeferOp. The main_slot, loading_slot, placeholder_slot, error_slot
    // will be resolved during slot_allocation phase by looking up the TemplateOp xrefs.
    let op = CreateOp::Defer(DeferOp {
        base: CreateOpBase { source_span: Some(defer_block.source_span), ..Default::default() },
        xref,
        slot: None,
        main_view: main_template_xref, // Now stores the TemplateOp xref, not the view xref
        main_slot: None,               // Will be resolved during slot allocation
        placeholder_view: placeholder_template_xref,
        placeholder_slot: None,
        loading_view: loading_template_xref,
        loading_slot: None,
        error_view: error_template_xref,
        error_slot: None,
        placeholder_minimum_time,
        loading_minimum_time,
        loading_after_time,
        // Config indices are set by configure_defer_instructions phase
        placeholder_config: None,
        loading_config: None,
        // resolver_fn is set by the resolve_defer_deps_fns phase if own_resolver_fn exists
        resolver_fn,
        own_resolver_fn,
        ssr_unique_id: None,
        flags,
    });

    if let Some(view) = job.view_mut(view_xref) {
        view.create.push(op);
    }

    // Ingest triggers in the order: hydrate -> regular -> prefetch
    // Angular ingests hydrate triggers first since they set up all other triggers during SSR.
    ingest_defer_triggers(
        job,
        view_xref,
        xref,
        defer_block.hydrate_triggers,
        DeferOpModifierKind::Hydrate,
    );
    let has_concrete_trigger = defer_block.triggers.has_any();
    ingest_defer_triggers(job, view_xref, xref, defer_block.triggers, DeferOpModifierKind::None);
    ingest_defer_triggers(
        job,
        view_xref,
        xref,
        defer_block.prefetch_triggers,
        DeferOpModifierKind::Prefetch,
    );

    // If no (non-prefetching or hydrating) defer triggers were provided, default to `idle`.
    if !has_concrete_trigger && let Some(view) = job.view_mut(view_xref) {
        view.create.push(CreateOp::DeferOn(DeferOnOp {
            base: CreateOpBase::default(),
            defer: xref,
            trigger: DeferTriggerKind::Idle,
            modifier: DeferOpModifierKind::None,
            target_xref: None,
            target_view: None,
            target_slot: None,
            target_slot_view_steps: None,
            target_name: None,
            delay: None,
            options: None,
        }));
    }
}

/// Ingests deferred block triggers into DeferOnOp and DeferWhenOp operations.
fn ingest_defer_triggers<'a>(
    job: &mut ComponentCompilationJob<'a>,
    view_xref: XrefId,
    defer_xref: XrefId,
    triggers: crate::ast::r3::R3DeferredBlockTriggers<'a>,
    modifier: DeferOpModifierKind,
) {
    // Handle 'when' condition trigger (creates DeferWhenOp)
    if let Some(when_trigger) = triggers.when {
        // Convert the when trigger expression to IR
        let condition = convert_ast_to_ir(job, when_trigger.value, Some(when_trigger.source_span));
        let op = UpdateOp::DeferWhen(DeferWhenOp {
            base: UpdateOpBase {
                source_span: Some(when_trigger.source_span),
                ..Default::default()
            },
            defer: defer_xref,
            condition,
            modifier,
        });
        if let Some(view) = job.view_mut(view_xref) {
            view.update.push(op);
        }
    }

    // Handle idle trigger
    if let Some(idle_trigger) = triggers.idle {
        let op = CreateOp::DeferOn(DeferOnOp {
            base: CreateOpBase {
                source_span: Some(idle_trigger.source_span),
                ..Default::default()
            },
            defer: defer_xref,
            trigger: DeferTriggerKind::Idle,
            modifier,
            target_xref: None,
            target_view: None,
            target_slot: None,
            target_slot_view_steps: None,
            target_name: None,
            // The optional `idle(<time>)` timeout (Angular's `trigger.timeout`).
            delay: idle_trigger.timeout,
            options: None,
        });
        if let Some(view) = job.view_mut(view_xref) {
            view.create.push(op);
        }
    }

    // Handle immediate trigger
    if let Some(immediate_trigger) = triggers.immediate {
        let op = CreateOp::DeferOn(DeferOnOp {
            base: CreateOpBase {
                source_span: Some(immediate_trigger.source_span),
                ..Default::default()
            },
            defer: defer_xref,
            trigger: DeferTriggerKind::Immediate,
            modifier,
            target_xref: None,
            target_view: None,
            target_slot: None,
            target_slot_view_steps: None,
            target_name: None,
            delay: None,
            options: None,
        });
        if let Some(view) = job.view_mut(view_xref) {
            view.create.push(op);
        }
    }

    // Handle timer trigger
    if let Some(timer_trigger) = triggers.timer {
        let op = CreateOp::DeferOn(DeferOnOp {
            base: CreateOpBase {
                source_span: Some(timer_trigger.source_span),
                ..Default::default()
            },
            defer: defer_xref,
            trigger: DeferTriggerKind::Timer,
            modifier,
            target_xref: None,
            target_view: None,
            target_slot: None,
            target_slot_view_steps: None,
            target_name: None,
            delay: Some(timer_trigger.delay),
            options: None,
        });
        if let Some(view) = job.view_mut(view_xref) {
            view.create.push(op);
        }
    }

    // Handle hover trigger
    if let Some(hover_trigger) = triggers.hover {
        let op = CreateOp::DeferOn(DeferOnOp {
            base: CreateOpBase {
                source_span: Some(hover_trigger.source_span),
                ..Default::default()
            },
            defer: defer_xref,
            trigger: DeferTriggerKind::Hover,
            modifier,
            target_xref: None,
            target_view: None,
            target_slot: None,
            target_slot_view_steps: None,
            target_name: hover_trigger.reference,
            delay: None,
            options: None,
        });
        if let Some(view) = job.view_mut(view_xref) {
            view.create.push(op);
        }
    }

    // Handle interaction trigger
    if let Some(interaction_trigger) = triggers.interaction {
        let op = CreateOp::DeferOn(DeferOnOp {
            base: CreateOpBase {
                source_span: Some(interaction_trigger.source_span),
                ..Default::default()
            },
            defer: defer_xref,
            trigger: DeferTriggerKind::Interaction,
            modifier,
            target_xref: None,
            target_view: None,
            target_slot: None,
            target_slot_view_steps: None,
            target_name: interaction_trigger.reference,
            delay: None,
            options: None,
        });
        if let Some(view) = job.view_mut(view_xref) {
            view.create.push(op);
        }
    }

    // Handle viewport trigger
    if let Some(viewport_trigger) = triggers.viewport {
        let options = viewport_trigger
            .options
            .map(|opts| convert_ast_to_ir(job, opts, Some(viewport_trigger.source_span)));
        let op = CreateOp::DeferOn(DeferOnOp {
            base: CreateOpBase {
                source_span: Some(viewport_trigger.source_span),
                ..Default::default()
            },
            defer: defer_xref,
            trigger: DeferTriggerKind::Viewport,
            modifier,
            target_xref: None,
            target_view: None,
            target_slot: None,
            target_slot_view_steps: None,
            target_name: viewport_trigger.reference,
            delay: None,
            options,
        });
        if let Some(view) = job.view_mut(view_xref) {
            view.create.push(op);
        }
    }

    // Handle never trigger
    if let Some(never_trigger) = triggers.never {
        let op = CreateOp::DeferOn(DeferOnOp {
            base: CreateOpBase {
                source_span: Some(never_trigger.source_span),
                ..Default::default()
            },
            defer: defer_xref,
            trigger: DeferTriggerKind::Never,
            modifier,
            target_xref: None,
            target_view: None,
            target_slot: None,
            target_slot_view_steps: None,
            target_name: None,
            delay: None,
            options: None,
        });
        if let Some(view) = job.view_mut(view_xref) {
            view.create.push(op);
        }
    }
}

/// Ingests a @let declaration.
fn ingest_let_declaration<'a>(
    job: &mut ComponentCompilationJob<'a>,
    view_xref: XrefId,
    let_decl: R3LetDeclaration<'a>,
) {
    let xref = job.allocate_xref_id();

    // Create op
    let declared_name = let_decl.name.clone();
    let create_op = CreateOp::DeclareLet(DeclareLetOp {
        base: CreateOpBase { source_span: Some(let_decl.source_span), ..Default::default() },
        xref,
        slot: None,
        name: let_decl.name,
    });

    // Convert the value expression from the let declaration to IR.
    let value =
        convert_ast_to_ir(job, let_decl.value, Some(job.skip_leading_trivia(let_decl.value_span)));

    // Update op
    let update_op = UpdateOp::StoreLet(StoreLetOp {
        base: UpdateOpBase { source_span: Some(let_decl.source_span), ..Default::default() },
        target: xref,
        target_slot: SlotId(0),
        declared_name,
        value,
    });

    if let Some(view) = job.view_mut(view_xref) {
        view.create.push(create_op);
        view.update.push(update_op);
    }
}

/// Converts R3 references to IR LocalRefs by taking ownership.
fn ingest_references_owned<'a>(
    allocator: &'a Allocator,
    references: Vec<'a, crate::ast::r3::R3Reference<'a>>,
) -> Vec<'a, LocalRef<'a>> {
    let mut local_refs = Vec::new_in(&allocator);

    for reference in references {
        local_refs.push(LocalRef { name: reference.name, target: reference.value });
    }

    local_refs
}

// ============================================================================
// Host Binding Ingestion
// ============================================================================

/// Input for ingesting host bindings.
///
/// This struct contains the parsed host binding metadata from a component or directive.
/// It mirrors Angular TypeScript's `HostBindingInput` interface in `ingest.ts`.
pub struct HostBindingInput<'a> {
    /// Name of the component/directive.
    pub component_name: Ident<'a>,
    /// CSS selector of the component/directive.
    pub component_selector: Ident<'a>,
    /// Host property bindings (`[prop]="expr"`).
    pub properties: Vec<'a, R3BoundAttribute<'a>>,
    /// Static host attributes (`attr="value"`).
    /// Uses OutputExpression to match TypeScript's `{[key: string]: o.Expression}`.
    /// Insertion-ordered like that object, since the order is the `hostAttrs` order.
    pub attributes: HostAttributes<'a>,
    /// Host event bindings (`(event)="handler"`).
    pub events: Vec<'a, R3BoundEvent<'a>>,
}

/// The static host attributes of a [`HostBindingInput`], in `hostAttrs` order.
pub type HostAttributes<'a> =
    IndexMap<Ident<'a>, crate::output::ast::OutputExpression<'a>, FxBuildHasher>;

/// Stores an expression from a host binding and returns an IrExpression that references it.
fn host_store_and_ref_expr<'a>(
    job: &mut HostBindingCompilationJob<'a>,
    expr: AngularExpression<'a>,
) -> Box<'a, IrExpression<'a>> {
    let id = job.store_expression(expr);
    Box::new_in(IrExpression::ExpressionRef(id), &job.allocator)
}

/// Converts an Angular expression to an IR expression for host bindings.
///
/// This function directly converts pipe expressions to their IR equivalents,
/// making them visible to subsequent phases like `pipe_creation`.
/// Other expressions are stored in the ExpressionStore and referenced by ID.
fn host_convert_ast_to_ir<'a>(
    job: &mut HostBindingCompilationJob<'a>,
    expr: AngularExpression<'a>,
    base: Option<Span>,
) -> Box<'a, IrExpression<'a>> {
    let allocator = job.allocator;

    match expr {
        // Convert BindingPipe to IrExpression::PipeBinding
        AngularExpression::BindingPipe(pipe) => {
            let pipe = pipe.unbox();
            let target = job.allocate_xref_id();

            let mut args = Vec::with_capacity_in(1 + pipe.args.len(), &allocator);

            // First argument is the pipe input expression
            let input_expr = host_convert_ast_to_ir(job, pipe.exp, base);
            args.push(input_expr.unbox());

            // Remaining arguments are the pipe arguments
            for arg in pipe.args {
                let arg_expr = host_convert_ast_to_ir(job, arg, base);
                args.push(arg_expr.unbox());
            }

            Box::new_in(
                IrExpression::PipeBinding(Box::new_in(
                    PipeBindingExpr {
                        target,
                        target_slot: SlotHandle::new(),
                        name: pipe.name,
                        args,
                        var_offset: None,
                        source_span: Some(pipe.source_span.to_span()),
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Non-null assertion is transparent - just unwrap and convert inner expression
        AngularExpression::NonNullAssert(nna) => {
            let nna = nna.unbox();
            host_convert_ast_to_ir(job, nna.expression, base)
        }

        // Convert SafePropertyRead (a?.b) to IR SafePropertyReadExpr
        AngularExpression::SafePropertyRead(safe) => {
            let safe = safe.unbox();
            let receiver = host_convert_ast_to_ir(job, safe.receiver, base);
            Box::new_in(
                IrExpression::SafePropertyRead(Box::new_in(
                    SafePropertyReadExpr {
                        receiver,
                        name: safe.name,
                        source_span: Some(safe.source_span.to_span()),
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert SafeKeyedRead (a?.[b]) to IR SafeKeyedReadExpr
        AngularExpression::SafeKeyedRead(safe) => {
            let safe = safe.unbox();
            let receiver = host_convert_ast_to_ir(job, safe.receiver, base);
            let index = host_convert_ast_to_ir(job, safe.key, base);
            Box::new_in(
                IrExpression::SafeKeyedRead(Box::new_in(
                    SafeKeyedReadExpr {
                        receiver,
                        index,
                        source_span: Some(safe.source_span.to_span()),
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert SafeCall (a?.()) to IR SafeInvokeFunctionExpr
        AngularExpression::SafeCall(safe) => {
            let safe = safe.unbox();
            let receiver = host_convert_ast_to_ir(job, safe.receiver, base);
            let mut args = Vec::with_capacity_in(safe.args.len(), &allocator);
            for arg in safe.args {
                let arg_expr = host_convert_ast_to_ir(job, arg, base);
                args.push(arg_expr.unbox());
            }
            Box::new_in(
                IrExpression::SafeInvokeFunction(Box::new_in(
                    SafeInvokeFunctionExpr {
                        receiver,
                        args,
                        source_span: convert_source_span(safe.span, base),
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert Binary expression - recursively convert operands to preserve pipes
        AngularExpression::Binary(bin) => {
            let bin = bin.unbox();
            let left = if bin.operation == crate::ast::expression::BinaryOperator::Assign {
                assignment_target(allocator, job.angular_version, bin.left)
            } else {
                bin.left
            };
            let lhs = host_convert_ast_to_ir(job, left, base);
            let rhs = host_convert_ast_to_ir(job, bin.right, base);

            Box::new_in(
                IrExpression::Binary(oxc_allocator::Box::new_in(
                    crate::ir::expression::BinaryExpr {
                        operator: convert_binary_op(bin.operation),
                        lhs,
                        rhs,
                        source_span: Some(bin.source_span.to_span()),
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert ParenthesizedExpression - recursively convert inner expression to preserve pipes
        AngularExpression::ParenthesizedExpression(paren) => {
            let paren = paren.unbox();
            let inner = host_convert_ast_to_ir(job, paren.expression, base);
            if drops_parens(job.angular_version) {
                return inner;
            }
            Box::new_in(
                IrExpression::Parenthesized(Box::new_in(
                    crate::ir::expression::IrParenthesizedExpr { expr: inner, source_span: None },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert Conditional expression (ternary) - recursively convert operands to preserve pipes
        AngularExpression::Conditional(cond) => {
            let cond = cond.unbox();
            let condition = host_convert_ast_to_ir(job, cond.condition, base);
            let true_exp = host_convert_ast_to_ir(job, cond.true_exp, base);
            let false_exp = host_convert_ast_to_ir(job, cond.false_exp, base);

            Box::new_in(
                IrExpression::Ternary(oxc_allocator::Box::new_in(
                    crate::ir::expression::TernaryExpr {
                        condition,
                        true_expr: true_exp,
                        false_expr: false_exp,
                        source_span: Some(cond.source_span.to_span()),
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert PropertyRead - recursively convert receiver to preserve pipes
        AngularExpression::PropertyRead(prop) => {
            let prop = prop.unbox();

            if matches!(prop.receiver, AngularExpression::ImplicitReceiver(_)) {
                Box::new_in(
                    IrExpression::LexicalRead(oxc_allocator::Box::new_in(
                        LexicalReadExpr {
                            name: prop.name,
                            source_span: Some(prop.source_span.to_span()),
                        },
                        &allocator,
                    )),
                    &allocator,
                )
            } else {
                let receiver = host_convert_ast_to_ir(job, prop.receiver, base);
                Box::new_in(
                    IrExpression::ResolvedPropertyRead(oxc_allocator::Box::new_in(
                        ResolvedPropertyReadExpr {
                            receiver,
                            name: prop.name,
                            optional: false,
                            source_span: Some(prop.source_span.to_span()),
                        },
                        &allocator,
                    )),
                    &allocator,
                )
            }
        }

        // Convert KeyedRead - recursively convert receiver and key to preserve pipes
        AngularExpression::KeyedRead(keyed) => {
            let keyed = keyed.unbox();
            let receiver = host_convert_ast_to_ir(job, keyed.receiver, base);
            let key = host_convert_ast_to_ir(job, keyed.key, base);
            Box::new_in(
                IrExpression::ResolvedKeyedRead(oxc_allocator::Box::new_in(
                    ResolvedKeyedReadExpr {
                        receiver,
                        key,
                        optional: false,
                        source_span: Some(keyed.source_span.to_span()),
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert Call - recursively convert receiver and args to preserve pipes
        AngularExpression::Call(call) => {
            let call = call.unbox();
            let receiver = host_convert_ast_to_ir(job, call.receiver, base);
            let mut args = Vec::with_capacity_in(call.args.len(), &allocator);
            for arg in call.args {
                let arg_expr = host_convert_ast_to_ir(job, arg, base);
                args.push(arg_expr.unbox());
            }
            Box::new_in(
                IrExpression::ResolvedCall(oxc_allocator::Box::new_in(
                    ResolvedCallExpr {
                        receiver,
                        args,
                        optional: false,
                        source_span: convert_source_span(call.span, base),
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert PrefixNot (!) - recursively convert operand to preserve pipes
        AngularExpression::PrefixNot(not) => {
            let not = not.unbox();
            let expr = host_convert_ast_to_ir(job, not.expression, base);
            Box::new_in(
                IrExpression::Not(oxc_allocator::Box::new_in(
                    crate::ir::expression::NotExpr {
                        expr,
                        source_span: Some(not.source_span.to_span()),
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert Unary (+/-) - recursively convert operand to preserve pipes
        AngularExpression::Unary(unary) => {
            let unary = unary.unbox();
            let expr = host_convert_ast_to_ir(job, unary.expr, base);
            let operator = match unary.operator {
                crate::ast::expression::UnaryOperator::Plus => {
                    crate::ir::expression::IrUnaryOperator::Plus
                }
                crate::ast::expression::UnaryOperator::Minus => {
                    crate::ir::expression::IrUnaryOperator::Minus
                }
                crate::ast::expression::UnaryOperator::Increment => {
                    crate::ir::expression::IrUnaryOperator::Increment
                }
                crate::ast::expression::UnaryOperator::Decrement => {
                    crate::ir::expression::IrUnaryOperator::Decrement
                }
            };
            Box::new_in(
                IrExpression::Unary(oxc_allocator::Box::new_in(
                    crate::ir::expression::UnaryExpr {
                        operator,
                        expr,
                        source_span: Some(unary.source_span.to_span()),
                        is_prefix: unary.is_prefix,
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert TypeofExpression - recursively convert operand to preserve pipes
        AngularExpression::TypeofExpression(typeof_expr) => {
            let typeof_expr = typeof_expr.unbox();
            let expr = host_convert_ast_to_ir(job, typeof_expr.expression, base);
            Box::new_in(
                IrExpression::Typeof(oxc_allocator::Box::new_in(
                    crate::ir::expression::TypeofExpr {
                        expr,
                        source_span: Some(typeof_expr.source_span.to_span()),
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert VoidExpression - recursively convert operand to preserve pipes
        AngularExpression::VoidExpression(void_expr) => {
            let void_expr = void_expr.unbox();
            let expr = host_convert_ast_to_ir(job, void_expr.expression, base);
            Box::new_in(
                IrExpression::Void(oxc_allocator::Box::new_in(
                    crate::ir::expression::VoidExpr {
                        expr,
                        source_span: Some(void_expr.source_span.to_span()),
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert LiteralArray - recursively convert elements to preserve pipes.
        // Spread elements (e.g. [...base, item]) are preserved via the spreads parallel vec.
        AngularExpression::LiteralArray(arr) => {
            let arr = arr.unbox();
            let mut elements = Vec::with_capacity_in(arr.expressions.len(), &allocator);
            let mut spreads = Vec::with_capacity_in(arr.expressions.len(), &allocator);
            for elem in arr.expressions {
                let is_spread = matches!(elem, AngularExpression::SpreadElement(_));
                let inner = if let AngularExpression::SpreadElement(s) = elem {
                    host_convert_ast_to_ir(job, s.unbox().expression, base)
                } else {
                    host_convert_ast_to_ir(job, elem, base)
                };
                elements.push(inner.unbox());
                spreads.push(is_spread);
            }
            Box::new_in(
                IrExpression::LiteralArray(Box::new_in(
                    crate::ir::expression::IrLiteralArrayExpr {
                        elements,
                        spreads,
                        source_span: None,
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert LiteralMap (object literal) - recursively convert values to preserve pipes.
        // Spread entries (e.g. { ...base, key: val }) are preserved: spread keys get a dummy
        // empty Ident with spreads[i] = true so later phases can emit them correctly.
        AngularExpression::LiteralMap(map) => {
            use crate::ast::expression::LiteralMapKey;
            let map = map.unbox();
            let mut keys = Vec::with_capacity_in(map.keys.len(), &allocator);
            let mut values = Vec::with_capacity_in(map.values.len(), &allocator);
            let mut quoted = Vec::with_capacity_in(map.keys.len(), &allocator);
            let mut spreads = Vec::with_capacity_in(map.keys.len(), &allocator);

            for (key, value) in map.keys.into_iter().zip(map.values.into_iter()) {
                match key {
                    LiteralMapKey::Property(prop) => {
                        keys.push(prop.key);
                        quoted.push(prop.quoted);
                        spreads.push(false);
                    }
                    LiteralMapKey::Spread(_) => {
                        keys.push(Ident::from(""));
                        quoted.push(false);
                        spreads.push(true);
                    }
                }
                let value_expr = host_convert_ast_to_ir(job, value, base);
                values.push(value_expr.unbox());
            }

            Box::new_in(
                IrExpression::LiteralMap(Box::new_in(
                    crate::ir::expression::IrLiteralMapExpr {
                        keys,
                        values,
                        quoted,
                        spreads,
                        source_span: convert_source_span(map.span, base),
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert TemplateLiteral - recursively convert inner expressions to preserve pipes
        // and arrow functions, matching the component-side converter.
        AngularExpression::TemplateLiteral(tl) => {
            let tl = tl.unbox();
            let mut elements = Vec::with_capacity_in(tl.elements.len(), &allocator);
            for elem in tl.elements.iter() {
                elements.push(crate::ir::expression::IrTemplateLiteralElement {
                    text: elem.text.clone(),
                    source_span: convert_source_span(elem.span, base),
                });
            }
            let mut expressions = Vec::with_capacity_in(tl.expressions.len(), &allocator);
            for expr in tl.expressions {
                let converted = host_convert_ast_to_ir(job, expr, base);
                expressions.push(converted.unbox());
            }
            Box::new_in(
                IrExpression::ResolvedTemplateLiteral(Box::new_in(
                    crate::ir::expression::ResolvedTemplateLiteralExpr {
                        elements,
                        expressions,
                        tagged: false,
                        source_span: convert_source_span(tl.span, base),
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert TaggedTemplateLiteral the same way, with the tag as the first expression.
        AngularExpression::TaggedTemplateLiteral(tagged) => {
            let tagged = tagged.unbox();
            let source_span = convert_source_span(tagged.span, base);
            let tl = tagged.template;
            let mut elements = Vec::with_capacity_in(tl.elements.len(), &allocator);
            for elem in &tl.elements {
                elements.push(crate::ir::expression::IrTemplateLiteralElement {
                    text: elem.text,
                    source_span: convert_source_span(elem.span, base),
                });
            }
            let mut expressions = Vec::with_capacity_in(tl.expressions.len() + 1, &allocator);
            expressions.push(host_convert_ast_to_ir(job, tagged.tag, base).unbox());
            for expr in tl.expressions {
                expressions.push(host_convert_ast_to_ir(job, expr, base).unbox());
            }
            Box::new_in(
                IrExpression::ResolvedTemplateLiteral(Box::new_in(
                    crate::ir::expression::ResolvedTemplateLiteralExpr {
                        elements,
                        expressions,
                        tagged: true,
                        source_span,
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Empty expression - convert directly to IrExpression::Empty, matching the
        // component-side converter.
        AngularExpression::Empty(empty) => {
            let empty = empty.unbox();
            Box::new_in(
                IrExpression::Empty(Box::new_in(
                    EmptyExpr { source_span: Some(empty.source_span.to_span()) },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert SpreadElement (a call argument such as `fn(...args)`) - recursively convert
        // the operand so the names it reads are resolved, and keep the spread.
        AngularExpression::SpreadElement(spread) => {
            let spread = spread.unbox();
            let source_span = None;
            let expr = host_convert_ast_to_ir(job, spread.expression, base);
            Box::new_in(
                IrExpression::Unary(oxc_allocator::Box::new_in(
                    crate::ir::expression::UnaryExpr {
                        operator: crate::ir::expression::IrUnaryOperator::Spread,
                        expr,
                        source_span,
                        is_prefix: true,
                    },
                    &allocator,
                )),
                &allocator,
            )
        }

        // Convert ArrowFunction - recursively convert the body so the names it reads are
        // resolved, then keep reads of the arrow's own parameters as plain variables.
        AngularExpression::ArrowFunction(arrow) => {
            let arrow = arrow.unbox();
            let source_span = Some(arrow.source_span.to_span());
            let mut params = Vec::with_capacity_in(arrow.parameters.len(), &allocator);
            for param in &arrow.parameters {
                params.push(crate::output::ast::FnParam { name: param.name });
            }
            let body = host_convert_ast_to_ir(job, arrow.body, base);
            let mut expr = IrExpression::ArrowFunction(Box::new_in(
                crate::ir::expression::ArrowFunctionExpr {
                    params,
                    body,
                    ops: Vec::new_in(&allocator),
                    var_offset: None,
                    hoisted: false,
                    source_span,
                },
                &allocator,
            ));
            update_parameter_references(&mut expr, allocator);
            Box::new_in(expr, &allocator)
        }

        // For all other expressions, store in ExpressionStore and return reference
        AngularExpression::LiteralPrimitive(mut literal) => {
            literal.source_span = mapped_source_span(convert_source_span(literal.span, base));
            host_store_and_ref_expr(job, AngularExpression::LiteralPrimitive(literal))
        }
        AngularExpression::RegularExpressionLiteral(mut regex) => {
            regex.source_span = mapped_source_span(base);
            host_store_and_ref_expr(job, AngularExpression::RegularExpressionLiteral(regex))
        }
        other => host_store_and_ref_expr(job, other),
    }
}

/// Converts an interpolation expression to an IR interpolation for host bindings.
fn host_convert_interpolation_to_ir<'a>(
    job: &mut HostBindingCompilationJob<'a>,
    expr: AngularExpression<'a>,
    base: Option<Span>,
) -> Box<'a, IrExpression<'a>> {
    let allocator = job.allocator;

    if let AngularExpression::Interpolation(interp_box) = expr {
        let interp = interp_box.unbox();

        let mut ir_expressions = Vec::new_in(&allocator);
        for inner_expr in interp.expressions {
            let converted = host_convert_ast_to_ir(job, inner_expr, base);
            ir_expressions.push(converted.unbox());
        }

        Box::new_in(
            IrExpression::Interpolation(Box::new_in(
                crate::ir::expression::Interpolation {
                    strings: interp.strings,
                    expressions: ir_expressions,
                    i18n_placeholders: Vec::new_in(&allocator),
                    source_span: base,
                },
                &allocator,
            )),
            &allocator,
        )
    } else {
        host_convert_ast_to_ir(job, expr, base)
    }
}

/// Process a host binding AST and convert it into a `HostBindingCompilationJob`.
///
/// This function is the entry point for host binding ingestion, mirroring
/// Angular TypeScript's `ingestHostBinding` function in `ingest.ts`.
///
/// The `pool_starting_index` parameter is used to ensure constant names don't conflict
/// when the host binding compilation follows template compilation. In Angular TypeScript,
/// both template and host binding compilation share the same ConstantPool instance.
/// In our implementation, we achieve the same effect by passing the template pool's
/// next index to the host binding compilation.
pub fn ingest_host_binding<'a>(
    allocator: &'a Allocator,
    input: HostBindingInput<'a>,
    pool_starting_index: u32,
) -> HostBindingCompilationJob<'a> {
    ingest_host_binding_with_version(allocator, input, pool_starting_index, None, None)
}

/// Ingest host bindings into a `HostBindingCompilationJob` with a specific Angular version.
pub fn ingest_host_binding_with_version<'a>(
    allocator: &'a Allocator,
    input: HostBindingInput<'a>,
    pool_starting_index: u32,
    angular_version: Option<crate::AngularVersion>,
    legacy_optional_chaining: Option<bool>,
) -> HostBindingCompilationJob<'a> {
    let mut job = HostBindingCompilationJob::with_pool_starting_index(
        &allocator,
        input.component_name,
        input.component_selector,
        pool_starting_index,
    );
    job.angular_version = angular_version;
    job.legacy_optional_chaining = legacy_optional_chaining;

    // Ingest host properties
    for property in input.properties {
        ingest_host_dom_property(&mut job, property);
    }

    // Ingest host attributes
    for (name, expr) in input.attributes {
        ingest_host_attribute(&mut job, name, expr);
    }

    // Ingest host events
    for event in input.events {
        ingest_host_event(&mut job, event);
    }

    job
}

/// Ingests a host DOM property binding.
///
/// This function processes `@HostBinding('property')` and `[hostProperty]` bindings.
/// It creates a `BindingOp` in the host binding unit's update list.
///
/// Ported from Angular's `ingestDomProperty` for host bindings in `ingest.ts`.
fn ingest_host_dom_property<'a>(
    job: &mut HostBindingCompilationJob<'a>,
    property: R3BoundAttribute<'a>,
) {
    use crate::ast::expression::BindingType;

    let allocator = job.allocator;

    // Determine binding kind, handling special prefixes
    // `parse_host_property_name` already took `attr.` off an attribute binding
    // (`[attr.attr.x]` binds `attr.x`). Angular's `ingestHostBinding` (ingest.ts)
    // strips it from every name, so an animation name loses it here, and its
    // kind still wins over the strip (`[@attr.foo]` stays the trigger `foo`).
    let (binding_kind, name) = if property.binding_type != BindingType::Attribute
        && property.name.starts_with("attr.")
    {
        let stripped = &property.name[5..];
        let kind = match property.binding_type {
            BindingType::LegacyAnimation => BindingKind::LegacyAnimation,
            BindingType::Animation => BindingKind::Animation,
            _ => BindingKind::Attribute,
        };
        (kind, Ident::from(allocator.alloc_str(stripped)))
    } else {
        let kind = match property.binding_type {
            BindingType::Property => BindingKind::Property,
            BindingType::Attribute => BindingKind::Attribute,
            BindingType::Class => BindingKind::ClassName,
            BindingType::Style => BindingKind::StyleProperty,
            BindingType::TwoWay => BindingKind::TwoWayProperty,
            // Before v20.2 Angular has no `animate.*` bindings: ngtsc binds
            // the name as a DOM property.
            BindingType::Animation
                if job.angular_version.is_some_and(|v| !v.supports_animate_instructions()) =>
            {
                BindingKind::Property
            }
            BindingType::Animation => BindingKind::Animation,
            BindingType::LegacyAnimation => BindingKind::LegacyAnimation,
        };
        // Angular's `parseHostStyleProperties` namespaces a CSS variable.
        let name = if kind == BindingKind::StyleProperty {
            let name =
                crate::styles::namespace_style_binding_name(&property.name, job.angular_version);
            Ident::from(allocator.alloc_str(&name))
        } else {
            property.name
        };
        (kind, name)
    };

    // Convert expression, handling interpolations
    let base = Some(property.source_span);
    let expression = if matches!(&property.value, AngularExpression::Interpolation(_)) {
        host_convert_interpolation_to_ir(job, property.value, base)
    } else {
        host_convert_ast_to_ir(job, property.value, base)
    };

    // Create a binding op in the update list
    let op = UpdateOp::Binding(BindingOp {
        base: UpdateOpBase { source_span: Some(property.source_span), ..Default::default() },
        target: job.root.xref,
        kind: binding_kind,
        name,
        expression,
        unit: property.unit,
        // Host property bindings recompute the context from the selector and
        // every concrete host (`calcHostBindingSecurityContexts`).
        // `style` / `class` / animation ops are specialized before sanitizers run.
        security_context: match binding_kind {
            BindingKind::Attribute | BindingKind::Property | BindingKind::TwoWayProperty => {
                crate::schema::host_binding_security_context_for(
                    job.component_selector.as_str(),
                    name.as_str(),
                    job.angular_version,
                )
            }
            _ => SecurityContext::None,
        },
        i18n_message: None,
        is_text_attribute: false,
    });

    job.root.update.push(op);
}

/// Security context for a static host attribute.
///
/// Same rules as host property bindings (`calcHostBindingSecurityContexts`).
fn compute_security_context(
    selector: &str,
    attr_name: &str,
    version: Option<crate::AngularVersion>,
) -> SecurityContext {
    crate::schema::host_binding_security_context_for(selector, attr_name, version)
}

/// Ingests a static host attribute.
///
/// Host attributes are static attributes that should be extracted to `hostAttrs`
/// on the component/directive definition. They are always marked for extraction.
///
/// Ported from Angular's `ingestHostAttribute` in `ingest.ts`.
/// Uses OutputExpression directly to match TypeScript's `o.Expression` parameter.
fn ingest_host_attribute<'a>(
    job: &mut HostBindingCompilationJob<'a>,
    name: Ident<'a>,
    value: crate::output::ast::OutputExpression<'a>,
) {
    use crate::ir::expression::IrExpression;
    use crate::ir::ops::{BindingOp, UpdateOp, UpdateOpBase};

    let allocator = job.allocator;

    // Compute security context based on selector and attribute name
    let security_context = compute_security_context(
        job.component_selector.as_str(),
        name.as_str(),
        job.angular_version,
    );

    // Wrap the OutputExpression in IrExpression::OutputExpr
    // This matches TypeScript which passes o.Expression directly to the IR
    let expression =
        Box::new_in(IrExpression::OutputExpr(Box::new_in(value, &allocator)), &allocator);

    // Create a BindingOp and add it to the UPDATE list, just like Angular's ingestHostAttribute.
    // The binding is marked as is_text_attribute: true, which means it will be extracted to
    // hostAttrs by the attribute_extraction phase.
    //
    // Angular's ingestHostAttribute (ingest.ts lines 178-200) does:
    //   const attrBinding = ir.createBindingOp(..., /* isTextAttribute */ true, ...);
    //   job.root.update.push(attrBinding);
    let binding_op = UpdateOp::Binding(BindingOp {
        base: UpdateOpBase { source_span: None, ..Default::default() },
        target: job.root.xref,
        kind: BindingKind::Attribute,
        name,
        expression,
        unit: None,
        security_context,
        i18n_message: None,
        // Host attributes should always be extracted to const hostAttrs, even if they are not
        // strictly text literals (see Angular's comment in ingest.ts line 191-192)
        is_text_attribute: true,
    });

    job.root.update.push(binding_op);
}

/// Ingests a host event binding.
///
/// This function processes `@HostListener('event')` and `(hostEvent)` bindings.
/// It creates a `ListenerOp` in the host binding unit's create list.
///
/// Ported from Angular's `ingestHostEvent` in `ingest.ts`.
/// The handler uses `makeListenerHandlerOps` which handles Chain expressions
/// (multiple statements separated by semicolons) by converting non-last
/// statements to ExpressionStatement ops and the last statement to the return.
fn ingest_host_event<'a>(job: &mut HostBindingCompilationJob<'a>, event: R3BoundEvent<'a>) {
    use crate::ast::expression::ParsedEventType;

    let allocator = job.allocator;

    // Extract expressions from Chain if present, otherwise wrap single expression in a vec.
    // Ported from Angular's makeListenerHandlerOps:
    // let handlerExprs: e.AST[] = handler instanceof e.Chain ? handler.expressions : [handler];
    let handler_exprs: std::vec::Vec<AngularExpression<'a>> =
        if let AngularExpression::Chain(chain) = event.handler {
            // Unbox the Chain to take ownership of the expressions
            let chain = chain.unbox();
            chain.expressions.into_iter().collect()
        } else {
            vec![event.handler]
        };

    // Handle Chain expressions (sequence of statements).
    // Ported from Angular's makeListenerHandlerOps in ingest.ts:
    // - All expressions except the last become ExpressionStatement ops in handler_ops
    // - The last expression becomes the handler_expression (wrapped in return)
    let mut handler_ops = Vec::new_in(&allocator);
    let mut handler_expr: Option<oxc_allocator::Box<'a, IrExpression<'a>>> = None;

    let exprs_count = handler_exprs.len();
    for (i, expr) in handler_exprs.into_iter().enumerate() {
        let ir_expr = host_convert_ast_to_ir(job, expr, Some(event.handler_span));

        if i == exprs_count - 1 {
            // Last expression becomes handler_expression
            handler_expr = Some(ir_expr);
        } else {
            // Non-last expressions become ExpressionStatement ops
            let expr_stmt =
                crate::output::ast::OutputStatement::Expression(oxc_allocator::Box::new_in(
                    crate::output::ast::ExpressionStatement {
                        expr: OutputExpression::WrappedIrNode(oxc_allocator::Box::new_in(
                            crate::output::ast::WrappedIrExpr {
                                node: ir_expr,
                                source_span: Some(event.source_span),
                            },
                            &allocator,
                        )),
                        source_span: Some(event.source_span),
                    },
                    &allocator,
                ));
            handler_ops.push(UpdateOp::Statement(StatementOp {
                base: UpdateOpBase::default(),
                statement: expr_stmt,
            }));
        }
    }

    // Match Angular's createListenerOp (compiler/src/template/pipeline/ir/src/ops/create.ts):
    //   isLegacyAnimationListener = legacyAnimationPhase !== null
    //
    // The raw phase string is preserved verbatim. Angular's binding parser already
    // lowercased + trimmed it via `splitAtPeriod` + `.toLowerCase()`, so `@anim.START`
    // arrives here as `start`. Phases other than `start`/`done` (e.g. `@anim.foo`) are
    // not silently dropped — they round-trip into the emitted instruction so the
    // output matches Angular byte-for-byte.
    //
    // A LegacyAnimation event with no phase (e.g. `@HostListener('@anim')`) leaves
    // is_animation_listener=false so reify emits a plain ɵɵlistener — matching
    // Angular's `isLegacyAnimationListener=false` path.
    //
    // Before v20.2 an `animate.*` host event is a plain listener.
    if event.event_type == ParsedEventType::Animation
        && job.angular_version.is_none_or(|v| v.supports_animate_instructions())
    {
        let root_xref = job.root.xref;
        let op = create_animation_listener_op(
            allocator,
            root_xref,
            None,
            true,
            event.name,
            handler_ops,
            handler_expr,
            event.source_span,
        );
        job.root.create.push(op);
        return;
    }

    let (legacy_animation_phase, target) = match event.event_type {
        ParsedEventType::LegacyAnimation => (event.phase.clone(), None),
        _ => (None, event.target.clone()),
    };
    let is_animation = legacy_animation_phase.is_some();

    let op = CreateOp::Listener(ListenerOp {
        base: CreateOpBase { source_span: Some(event.source_span), ..Default::default() },
        target: job.root.xref,
        target_slot: SlotId(0), // Will be set during slot allocation
        tag: None,              // Host bindings don't have an element tag
        host_listener: true,
        name: event.name,
        handler_expression: handler_expr,
        handler_ops,
        handler_fn_name: None,
        consume_fn_name: None,
        is_animation_listener: is_animation,
        legacy_animation_phase,
        event_target: target,
        consumes_dollar_event: false, // Set during resolve_dollar_event phase
    });

    job.root.create.push(op);
}

/// Converts an i18n metadata from R3 AST to IR I18nPlaceholder.
///
/// Angular's ingestIfBlock and ingestSwitchBlock check that branch/case i18n metadata
/// is specifically a BlockPlaceholder type and extract its start_name/close_name.
///
/// Ported from Angular's i18n handling in `ingest.ts` (lines 531-537, 1088-1094).
/// Returns `Ok(Some(placeholder))` for valid BlockPlaceholder metadata,
/// `Ok(None)` when no i18n metadata is present, or `Err(())` when an
/// unexpected metadata type is encountered (matching Angular's throw behavior).
fn convert_i18n_meta_to_placeholder<'a>(
    i18n: Option<I18nMeta<'a>>,
    diagnostics: &mut std::vec::Vec<OxcDiagnostic>,
    source_span: oxc_span::Span,
    block_name: &str,
) -> Result<Option<I18nPlaceholder<'a>>, ()> {
    match i18n {
        Some(I18nMeta::Node(I18nNode::BlockPlaceholder(bp))) => {
            Ok(Some(I18nPlaceholder::new(bp.start_name, Some(bp.close_name))))
        }
        Some(I18nMeta::BlockPlaceholder(bp)) => {
            Ok(Some(I18nPlaceholder::new(bp.start_name, Some(bp.close_name))))
        }
        // Reference: ingest.ts lines 533-537, 587-591
        // Angular throws an assertion error for unexpected i18n metadata types.
        // We report a diagnostic and return Err to stop ingestion of this block,
        // matching Angular's fail-fast behavior.
        Some(_) => {
            diagnostics.push(
                OxcDiagnostic::error(format!("Unhandled i18n metadata type for {block_name}"))
                    .with_label(source_span),
            );
            Err(())
        }
        None => Ok(None),
    }
}

/// Animation attribute prefix that should be skipped for content projection.
const ANIMATE_PREFIX: &str = "animate.";

/// The ng-template tag name - should not be passed along for directive matching.
const NG_TEMPLATE_TAG_NAME: &str = "ng-template";

/// Infers tag name and attributes for content projection from control flow blocks.
///
/// When converting from `*ngIf` to `@if`, content projection behavior changes because the
/// conditional is placed *around* elements rather than *on* them. This function aims to
/// preserve the old behavior by copying the tag name and attributes from a single root
/// element to the surrounding template.
///
/// Returns the tag name to use for the control flow template, or None if:
/// - There are multiple root nodes (excluding comments and @let)
/// - The single root is not an element or template
/// - The tag name is "ng-template"
///
/// Ported from Angular's `ingestControlFlowInsertionPoint` in `ingest.ts` (lines 1834-1918).
fn ingest_control_flow_insertion_point<'a, 'b>(
    job: &mut ComponentCompilationJob<'a>,
    parent_xref: XrefId,
    xref: XrefId,
    children: &'b [R3Node<'a>],
) -> Option<Ident<'a>> {
    // Find the single root element or template
    let mut root: Option<RootNodeRef<'a, 'b>> = None;

    for child in children {
        // Skip over comment nodes and @let declarations since
        // it doesn't matter where they end up in the DOM.
        // NOTE: TypeScript does NOT skip whitespace-only text nodes here,
        // so we must not skip them either to match the behavior.
        match child {
            R3Node::Comment(_) | R3Node::LetDeclaration(_) => continue,
            R3Node::Element(elem) => {
                // We can only infer the tag name/attributes if there's a single root node.
                if root.is_some() {
                    return None;
                }
                root = Some(RootNodeRef::Element(elem));
            }
            R3Node::Template(tmpl) if tmpl.tag_name.is_some() => {
                // Templates with a tag name (e.g., `<div *foo></div>`)
                if root.is_some() {
                    return None;
                }
                root = Some(RootNodeRef::Template(tmpl));
            }
            _ => {
                // Any other node type means we can't infer
                return None;
            }
        }
    }

    // If we've found a single root node, its tag name and attributes can be
    // copied to the surrounding template to be used for content projection.
    let root = root?;
    let allocator = job.allocator;

    // Collect static attributes for content projection purposes.
    // Before v20.2 `animate.*` attributes are plain ones and are copied too.
    let animate = job.angular_version.is_none_or(|v| v.supports_animate_instructions());
    let attributes = root.attributes();
    for attr in attributes {
        let attr_name = attr.name.as_str();
        // Skip animation attributes
        if animate && attr_name.starts_with(ANIMATE_PREFIX) {
            continue;
        }

        let security_context = crate::schema::get_security_context_for(
            NG_TEMPLATE_TAG_NAME,
            attr_name,
            job.angular_version,
        );
        let value_expr = create_string_literal_atom(allocator, attr.value.clone());

        // Handle i18n message if present (for i18n-* attribute markers)
        // This matches Angular's asMessage(attr.i18n) in ingest.ts line 1879
        //
        // Angular TS stores the i18n.Message object reference directly. We store the
        // instance_id as a dedup key. When the SAME attribute is encountered twice
        // (once for the conditional via ingestControlFlowInsertionPoint, once for the
        // element via ingestStaticAttributes), they share the same instance_id since
        // it's assigned during parsing and survives moves/copies.
        //
        // Different attributes (even with the same content) get DIFFERENT instance_ids,
        // which is crucial for correct const deduplication.
        let i18n_message = if let Some(I18nMeta::Message(ref message)) = attr.i18n {
            let instance_id = message.instance_id;

            // Store i18n message metadata for later phases (only if not already stored)
            if !job.i18n_message_metadata.contains_key(&instance_id) {
                let metadata = I18nMessageMetadata::from_message(allocator, message);
                job.i18n_message_metadata.insert(instance_id, metadata);
            }

            Some(instance_id)
        } else {
            None
        };

        let binding_op = UpdateOp::Binding(BindingOp {
            base: UpdateOpBase { source_span: Some(attr.source_span), ..Default::default() },
            target: xref,
            kind: BindingKind::Attribute,
            name: attr.name.clone(),
            expression: Box::new_in(value_expr, &allocator),
            unit: None,
            security_context,
            i18n_message,
            is_text_attribute: true, // Static attributes are text attributes
        });

        // Add to PARENT view's update list (not the embedded view).
        // The target is still the embedded view's xref, but the op belongs to the parent.
        if let Some(view) = job.view_mut(parent_xref) {
            view.update.push(binding_op);
        }
    }

    // Also collect the inputs since they participate in content projection as well.
    // Note: TDB used to collect outputs but didn't pass them to the template instruction.
    let inputs = root.inputs();
    for input in inputs {
        // Skip animation, legacy animation, and attribute bindings
        // (matching TypeScript's ingestControlFlowInsertionPoint behavior)
        let binding_type = input.binding_type;
        if binding_type == crate::ast::expression::BindingType::Animation
            || binding_type == crate::ast::expression::BindingType::LegacyAnimation
            || binding_type == crate::ast::expression::BindingType::Attribute
        {
            continue;
        }

        let security_context = crate::schema::get_security_context_for(
            NG_TEMPLATE_TAG_NAME,
            &input.name,
            job.angular_version,
        );

        let extracted_attr_op = CreateOp::ExtractedAttribute(ExtractedAttributeOp {
            base: CreateOpBase { source_span: Some(input.source_span), ..Default::default() },
            target: xref,
            binding_kind: BindingKind::Property,
            namespace: None,
            name: input.name.clone(),
            value: None,
            security_context,
            truthy_expression: false,
            i18n_context: None,
            i18n_message: None,
            trusted_value_fn: None,
        });

        // Add to PARENT view's create list (not the embedded view).
        if let Some(view) = job.view_mut(parent_xref) {
            view.create.push(extracted_attr_op);
        }
    }

    // Get the tag name
    let tag_name = root.tag_name();

    if job.angular_version.map_or(true, |v| v.strips_namespaced_block_tag()) {
        // 22.2.2+ matches the root tag against ng-content tag selectors, so the
        // namespace prefix is stripped upstream (`rawTagName ?
        // splitNsName(rawTagName)[1] : null`); `ng-template` is checked on the
        // stripped name. See `angular/angular@0244a1cb3`.
        if tag_name.as_str().is_empty() {
            return None;
        }
        let (namespace, stripped) = split_ns_name(tag_name.as_str());
        if stripped == NG_TEMPLATE_TAG_NAME {
            return None;
        }
        if namespace.is_some() {
            return Some(Ident::from(allocator.alloc_str(stripped)));
        }
        return Some(tag_name);
    }

    // Don't pass along `ng-template` tag name since it enables directive matching.
    if tag_name.as_str() == NG_TEMPLATE_TAG_NAME { None } else { Some(tag_name) }
}

/// Reference to either an R3Element or R3Template for the root node.
enum RootNodeRef<'a, 'b> {
    Element(&'b R3Element<'a>),
    Template(&'b R3Template<'a>),
}

impl<'a, 'b> RootNodeRef<'a, 'b> {
    fn attributes(&self) -> &[R3TextAttribute<'a>] {
        match self {
            RootNodeRef::Element(elem) => &elem.attributes,
            RootNodeRef::Template(tmpl) => &tmpl.attributes,
        }
    }

    fn inputs(&self) -> &[R3BoundAttribute<'a>] {
        match self {
            RootNodeRef::Element(elem) => &elem.inputs,
            RootNodeRef::Template(tmpl) => &tmpl.inputs,
        }
    }

    fn tag_name(&self) -> Ident<'a> {
        match self {
            RootNodeRef::Element(elem) => elem.name.clone(),
            RootNodeRef::Template(tmpl) => {
                // Template should have a tag_name since we checked for it
                tmpl.tag_name.clone().unwrap_or_else(|| Ident::from(""))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::r3::I18nMessage;
    use oxc_allocator::Allocator;

    /// Issue #1: convert_i18n_meta_to_placeholder should return Err for unexpected
    /// i18n metadata types, matching Angular's throw behavior.
    /// Angular reference: ingest.ts lines 533-537, 587-591, 970-974
    #[test]
    fn convert_i18n_meta_to_placeholder_returns_err_for_unexpected_type() {
        let allocator = Allocator::default();
        let mut diagnostics = std::vec::Vec::new();

        // Create an unexpected i18n metadata type (Message instead of BlockPlaceholder).
        // Control flow blocks should only have BlockPlaceholder metadata.
        let unexpected_i18n = I18nMeta::Message(I18nMessage {
            instance_id: 0,
            nodes: Vec::new_in(&&allocator),
            meaning: Ident::from(""),
            description: Ident::from(""),
            custom_id: Ident::from(""),
            id: Ident::from(""),
            legacy_ids: Vec::new_in(&&allocator),
            message_string: Ident::from(""),
            placeholder_sources: Vec::new_in(&&allocator),
            associated_message_id: Ident::from(""),
            spans: Vec::new_in(&&allocator),
        });

        let result = convert_i18n_meta_to_placeholder(
            Some(unexpected_i18n),
            &mut diagnostics,
            oxc_span::SPAN,
            "@for",
        );

        assert!(result.is_err(), "Should return Err for unexpected i18n metadata type");
        assert_eq!(diagnostics.len(), 1, "Should push exactly one diagnostic");
        assert!(
            diagnostics[0].message.contains("Unhandled i18n metadata type for @for"),
            "Diagnostic message should name the specific block type, got: {}",
            diagnostics[0].message,
        );
    }

    /// Issue #1: convert_i18n_meta_to_placeholder should return Ok(None) when
    /// no i18n metadata is present.
    #[test]
    fn convert_i18n_meta_to_placeholder_returns_none_for_absent_metadata() {
        let mut diagnostics = std::vec::Vec::new();

        let result =
            convert_i18n_meta_to_placeholder(None, &mut diagnostics, oxc_span::SPAN, "@if");

        assert!(result.is_ok(), "Should return Ok for absent metadata");
        assert!(result.unwrap().is_none(), "Should return None when no i18n metadata");
        assert!(diagnostics.is_empty(), "Should not push any diagnostics");
    }

    /// Issue #2: get_computed_for_loop_variable_expression should return Err for
    /// unknown loop variables, matching Angular's AssertionError throw.
    /// Angular reference: ingest.ts lines 1043-1044
    #[test]
    fn get_computed_for_loop_variable_expression_returns_err_for_unknown_var() {
        let allocator = Allocator::default();
        let mut diagnostics = std::vec::Vec::new();
        let index_name = Ident::from("ɵ$index_0");
        let count_name = Ident::from("ɵ$count_0");

        let result = get_computed_for_loop_variable_expression(
            &allocator,
            "$unknown",
            &index_name,
            &count_name,
            &mut diagnostics,
        );

        assert!(result.is_err(), "Should return Err for unknown loop variable");
        assert_eq!(diagnostics.len(), 1, "Should push exactly one diagnostic");
        assert!(
            diagnostics[0].message.contains("unknown @for loop variable $unknown"),
            "Diagnostic should name the unknown variable"
        );
    }

    /// Issue #2: get_computed_for_loop_variable_expression should return Ok for
    /// all known loop variables ($index, $count, $first, $last, $even, $odd).
    #[test]
    fn get_computed_for_loop_variable_expression_returns_ok_for_known_vars() {
        let allocator = Allocator::default();
        let index_name = Ident::from("ɵ$index_0");
        let count_name = Ident::from("ɵ$count_0");

        for var in &["$index", "$count", "$first", "$last", "$even", "$odd"] {
            let mut diagnostics = std::vec::Vec::new();
            let result = get_computed_for_loop_variable_expression(
                &allocator,
                var,
                &index_name,
                &count_name,
                &mut diagnostics,
            );

            assert!(result.is_ok(), "Should return Ok for known variable {var}");
            assert!(diagnostics.is_empty(), "Should not push diagnostics for {var}");
        }
    }
}
