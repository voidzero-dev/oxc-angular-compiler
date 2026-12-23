//! Reify phase.
//!
//! Converts IR operations to Output AST statements.
//!
//! After this phase, the create_statements and update_statements fields
//! of each ViewCompilationUnit are populated with the generated JavaScript
//! statements that call the Angular runtime instructions.
//!
//! Ported from Angular's `template/pipeline/src/phases/reify.ts`.

mod angular_expression;
pub(crate) mod ir_expression;
mod statements;
pub(crate) mod utils;

use oxc_allocator::{Box, Vec as OxcVec};
use oxc_diagnostics::OxcDiagnostic;
use oxc_span::Span;
use oxc_str::Ident;
use rustc_hash::FxHashMap;
use std::cell::RefCell;

use crate::AngularVersion;
use crate::ast::expression::AngularExpression;
use crate::ir::enums::{BindingKind, DeferOpModifierKind, DeferTriggerKind};
use crate::ir::expression::{
    IrExpression, VisitorContextFlag, transform_expressions_in_create_op,
    transform_expressions_in_update_op,
};
use crate::ir::ops::{ControlArguments, CreateOp, UpdateOp, XrefId};
use crate::output::ast::{
    ArrowFunctionBody, ArrowFunctionExpr, FnParam, FunctionExpr, InvokeFunctionExpr,
    LiteralArrayExpr, LiteralExpr, LiteralValue, OutputExpression, OutputStatement, ReadPropExpr,
    ReadVarExpr, ReturnStatement, clone_output_statement,
};
use crate::parser::TemplateSyntax;
use crate::pipeline::compilation::{
    ComponentCompilationJob, HostBindingCompilationJob, TemplateCompilationMode,
    ViewCompilationUnit,
};
use crate::pipeline::constant_pool::ConstantPool;
use crate::pipeline::expression_store::ExpressionStore;
use crate::r3::Identifiers;

use angular_expression::convert_angular_expression;
use ir_expression::convert_ir_expression;
use statements::*;

use crate::output::ast::ExpressionStatement;

/// Converts an OutputStatement that may contain WrappedIrNode expressions
/// to a proper OutputStatement with all IR expressions converted.
fn convert_statement_ir_nodes<'a>(
    allocator: &'a oxc_allocator::Allocator,
    core_namespace: &'a str,
    stmt: &OutputStatement<'a>,
    expressions: &ExpressionStore<'a>,
    root_xref: XrefId,
    diagnostics: &mut Vec<OxcDiagnostic>,
) -> OutputStatement<'a> {
    match stmt {
        OutputStatement::Return(ret) => {
            let converted_expr = convert_output_expr_ir_nodes(
                allocator,
                core_namespace,
                &ret.value,
                expressions,
                root_xref,
            );
            OutputStatement::Return(Box::new_in(
                ReturnStatement { value: converted_expr, source_span: ret.source_span },
                &allocator,
            ))
        }
        OutputStatement::Expression(expr_stmt) => {
            let converted_expr = convert_output_expr_ir_nodes(
                allocator,
                core_namespace,
                &expr_stmt.expr,
                expressions,
                root_xref,
            );
            OutputStatement::Expression(Box::new_in(
                ExpressionStatement { expr: converted_expr, source_span: expr_stmt.source_span },
                &allocator,
            ))
        }
        // Other statement types pass through (they don't contain WrappedIrNode)
        OutputStatement::DeclareVar(_)
        | OutputStatement::DeclareFunction(_)
        | OutputStatement::If(_)
        | OutputStatement::TsIgnore => {
            // These shouldn't appear in listener handler_ops.
            // Emit a warning for unexpected statement types.
            diagnostics.push(OxcDiagnostic::warn(
                "Unexpected statement type in handler_ops. Only Return and Expression statements are expected."
            ));
            // Return the statement unchanged as a fallback
            clone_output_statement(stmt, &allocator)
        }
    }
}

/// Converts an OutputExpression that may be a WrappedIrNode to a proper OutputExpression.
fn convert_output_expr_ir_nodes<'a>(
    allocator: &'a oxc_allocator::Allocator,
    core_namespace: &'a str,
    expr: &OutputExpression<'a>,
    expressions: &ExpressionStore<'a>,
    root_xref: XrefId,
) -> OutputExpression<'a> {
    match expr {
        OutputExpression::WrappedIrNode(wrapped) => {
            // Convert the wrapped IR expression to a proper output expression
            convert_ir_expression(allocator, core_namespace, &wrapped.node, expressions, root_xref)
        }
        // All other expressions are already proper output expressions
        // Clone them to get owned values
        other => other.clone_in(allocator),
    }
}

/// Version-dependent choices for reifying ops.
#[derive(Debug, Clone, Copy)]
struct ReifyOptions {
    /// Whether to use standalone `ɵɵinterpolate*` (Angular 20+) or combined
    /// `ɵɵpropertyInterpolate*`/`ɵɵattributeInterpolate*` (Angular 19-).
    supports_value_interpolation: bool,
    /// Whether to use `ɵɵdomProperty` (Angular 20+) or `ɵɵhostProperty` (Angular 19-).
    supports_dom_property: bool,
    /// Whether an interpolation call keeps a trailing `""` argument
    /// (before v20.0.0-next.2).
    keeps_trailing_empty_string: bool,
    /// Which template property names are ARIA bindings.
    aria: AriaBindings,
    /// Whether `ɵɵdomTemplate` exists (v20.1.0-next.3+).
    supports_dom_template: bool,
    /// Whether `ɵɵlistener` takes `useCapture` before the global event target
    /// (before v20.0.0-next.3).
    listener_takes_use_capture: bool,
    /// Whether a trigger without the element it names (`on hover(a)`) compiles, to `null`. It
    /// came with triggers that need no `@placeholder` (v20.0.1+ / v20.1.0-next.0+).
    unresolved_triggers: bool,
}

impl ReifyOptions {
    /// The options for `version`; `None` means the latest version.
    fn new(version: Option<AngularVersion>) -> Self {
        Self {
            supports_value_interpolation: version.is_none_or(|v| v.supports_value_interpolation()),
            supports_dom_property: version.is_none_or(|v| v.supports_dom_property()),
            keeps_trailing_empty_string: version
                .is_some_and(|v| !v.drops_trailing_empty_interpolation_string()),
            aria: AriaBindings::new(version),
            supports_dom_template: version.is_none_or(|v| v.supports_dom_only_templates()),
            listener_takes_use_capture: version.is_some_and(|v| !v.listener_drops_use_capture()),
            unresolved_triggers: TemplateSyntax::of(version).triggers_without_placeholder,
        }
    }
}

/// How a template property binding with an ARIA name is reified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AriaBindings {
    /// Before v20.2.0-next.2: like any other property.
    None,
    /// v20.2.0-next.2 to v20.3.2 and v21.0.0-next.0 to next.4: a name that
    /// starts with `aria` (`isAriaProperty`) is `ɵɵariaProperty(name)` in Full
    /// mode and `ɵɵattribute(ariaAttrName(name))` in DomOnly mode.
    AriaPrefix,
    /// Later: an `aria-*` name is `ɵɵariaProperty(name)` in Full mode. In
    /// DomOnly mode binding specialization already made it an attribute.
    AriaDashPrefix,
}

impl AriaBindings {
    fn new(version: Option<AngularVersion>) -> Self {
        match version {
            None => Self::AriaDashPrefix,
            Some(v) if !v.supports_aria_property() => Self::None,
            Some(v) if v.reifies_host_aria_properties_as_attributes() => Self::AriaPrefix,
            Some(_) => Self::AriaDashPrefix,
        }
    }

    /// Whether `name` is an ARIA binding name.
    fn matches(self, name: &str) -> bool {
        match self {
            Self::None => false,
            Self::AriaPrefix => is_aria_property(name),
            Self::AriaDashPrefix => is_aria_attribute(name),
        }
    }
}

/// Context for reifying operations, holding information needed across views.
struct ReifyContext<'a> {
    /// Map from view xref to its function name (set by naming phase).
    view_fn_names: FxHashMap<XrefId, Ident<'a>>,
    /// Map from view xref to its declaration count.
    view_decls: FxHashMap<XrefId, u32>,
    /// Map from view xref to its variable count.
    view_vars: FxHashMap<XrefId, u32>,
    /// Template compilation mode (Full or DomOnly).
    mode: TemplateCompilationMode,
    /// Whether to use `ɵɵconditionalCreate` (Angular 20+) or `ɵɵtemplate` (Angular 19-).
    supports_conditional_create: bool,
    /// Version-dependent choices for update ops.
    options: ReifyOptions,
    /// Namespace identifier for `@angular/core` runtime imports (`i0.ɵɵ*`).
    core_namespace: &'a str,
}

/// Records the error of Angular's `reifyIrExpression` for an expression without content, as in
/// `@defer (when )`.
fn reject_empty(
    expr: &IrExpression<'_>,
    expressions: &ExpressionStore<'_>,
    diagnostics: &mut Vec<OxcDiagnostic>,
) {
    let is_empty = match expr {
        IrExpression::Empty(_) => true,
        IrExpression::Ast(ast) => matches!(**ast, AngularExpression::Empty(_)),
        IrExpression::ExpressionRef(id) => {
            matches!(expressions.get(*id), AngularExpression::Empty(_))
        }
        _ => false,
    };
    if is_empty {
        diagnostics.push(OxcDiagnostic::error(
            "AssertionError: Unsupported reification of ir.Expression kind: EmptyExpr",
        ));
    }
}

/// [`reject_empty`] for the value that the callback of an `[animate.*]` binding returns.
fn reject_empty_result(
    op: &UpdateOp<'_>,
    expressions: &ExpressionStore<'_>,
    diagnostics: &mut Vec<OxcDiagnostic>,
) {
    if let UpdateOp::Statement(op) = op
        && let OutputStatement::Return(statement) = &op.statement
        && let OutputExpression::WrappedIrNode(expr) = &statement.value
    {
        reject_empty(&expr.node, expressions, diagnostics);
    }
}

/// Reifies IR expressions to Output AST.
///
/// This phase converts all IR operations into output statements containing
/// runtime instruction calls (ɵɵelementStart, ɵɵtext, ɵɵproperty, etc.).
pub fn reify(job: &mut ComponentCompilationJob<'_>) {
    let allocator = job.allocator;
    let root_xref = job.root.xref;
    let mode = job.mode;
    let mut diagnostics = Vec::new();

    // Build context with view function names, decl counts, and var counts.
    // This allows us to reference embedded view functions when reifying TemplateOp/RepeaterCreate/Projection.
    let mut view_fn_names = FxHashMap::default();
    let mut view_decls = FxHashMap::default();
    let mut view_vars = FxHashMap::default();
    for view in job.all_views() {
        if let Some(fn_name) = &view.fn_name {
            view_fn_names.insert(view.xref, fn_name.clone());
        }
        if let Some(decl_count) = view.decl_count {
            view_decls.insert(view.xref, decl_count);
        }
        if let Some(vars) = view.vars {
            view_vars.insert(view.xref, vars);
        }
    }
    let supports_conditional_create = job.supports_conditional_create();
    let options = ReifyOptions::new(job.angular_version);
    let ctx = ReifyContext {
        view_fn_names,
        view_decls,
        view_vars,
        mode,
        supports_conditional_create,
        options,
        core_namespace: job.core_namespace.as_str(),
    };

    // Collect xrefs of embedded views (excluding root) before splitting borrows
    let embedded_xrefs: std::vec::Vec<XrefId> =
        job.all_views().filter(|v| v.xref != root_xref).map(|v| v.xref).collect();

    // Process root view first using split borrow
    {
        let ComponentCompilationJob { expressions, root, pool, .. } = job;
        let (create_stmts, update_stmts) = reify_view_to_stmts(
            &allocator,
            root,
            expressions,
            pool,
            root_xref,
            &ctx,
            &mut diagnostics,
        );
        root.create_statements.extend(create_stmts);
        root.update_statements.extend(update_stmts);
    }

    // Process embedded views using split borrow
    for xref in embedded_xrefs {
        let ComponentCompilationJob { expressions, views, pool, .. } = job;
        if let Some(view) = views.get_mut(&xref) {
            let view = view.as_mut();
            let (create_stmts, update_stmts) = reify_view_to_stmts(
                &allocator,
                view,
                expressions,
                pool,
                root_xref,
                &ctx,
                &mut diagnostics,
            );
            view.create_statements.extend(create_stmts);
            view.update_statements.extend(update_stmts);
        }
    }

    job.diagnostics.extend(diagnostics);
}

/// Settings shared by every operation reified for one compilation job.
struct ArrowFunctionReifier<'a, 'b> {
    allocator: &'a oxc_allocator::Allocator,
    core_namespace: &'a str,
    expressions: &'b ExpressionStore<'a>,
    root_xref: XrefId,
    mode: TemplateCompilationMode,
    options: ReifyOptions,
    pool: RefCell<&'b mut ConstantPool<'a>>,
    diagnostics: RefCell<&'b mut Vec<OxcDiagnostic>>,
}

impl<'a> ArrowFunctionReifier<'a, '_> {
    /// Replaces a hoisted arrow function with `ɵɵarrowFunction(varOffset, factory, ctx)`,
    /// where `factory` is a shared constant `(ctx, view) => (params) => body`.
    ///
    /// Ported from the `ArrowFunction` case of `reifyIrExpression` and from
    /// `getArrowFunctionFactory` in Angular's `reify.ts`.
    fn reify(&self, expr: &mut IrExpression<'a>) {
        let IrExpression::ArrowFunction(arrow_fn) = expr else { return };
        if !arrow_fn.hoisted {
            return;
        }
        let allocator = self.allocator;
        let Some(var_offset) = arrow_fn.var_offset else {
            self.diagnostics.borrow_mut().push(OxcDiagnostic::error(
                "AssertionError: variable offset was not assigned to arrow function",
            ));
            return;
        };

        let mut statements = OxcVec::new_in(&allocator);
        for op in &arrow_fn.ops {
            if let UpdateOp::Statement(stmt_op) = op {
                statements.push(convert_statement_ir_nodes(
                    allocator,
                    self.core_namespace,
                    &stmt_op.statement,
                    self.expressions,
                    self.root_xref,
                    &mut self.diagnostics.borrow_mut(),
                ));
            } else if let Some(stmt) = reify_update_op(
                allocator,
                self.core_namespace,
                op,
                self.expressions,
                self.root_xref,
                self.mode,
                &mut self.diagnostics.borrow_mut(),
                self.options,
            ) {
                statements.push(stmt);
            }
        }
        let value = convert_ir_expression(
            allocator,
            self.core_namespace,
            &arrow_fn.body,
            self.expressions,
            self.root_xref,
        );
        let body = if statements.is_empty() {
            ArrowFunctionBody::Expression(Box::new_in(value, &allocator))
        } else {
            statements.push(OutputStatement::Return(Box::new_in(
                ReturnStatement { value, source_span: None },
                &allocator,
            )));
            ArrowFunctionBody::Statements(statements)
        };

        let mut params = OxcVec::with_capacity_in(arrow_fn.params.len(), &allocator);
        for param in &arrow_fn.params {
            params.push(FnParam { name: param.name });
        }
        let inner = OutputExpression::ArrowFunction(Box::new_in(
            ArrowFunctionExpr { params, body, source_span: arrow_fn.source_span },
            &allocator,
        ));

        let mut factory_params = OxcVec::with_capacity_in(2, &allocator);
        factory_params.push(FnParam { name: Ident::from("ctx") });
        factory_params.push(FnParam { name: Ident::from("view") });
        let factory = OutputExpression::ArrowFunction(Box::new_in(
            ArrowFunctionExpr {
                params: factory_params,
                body: ArrowFunctionBody::Expression(Box::new_in(inner, &allocator)),
                source_span: None,
            },
            &allocator,
        ));
        let factory_ref =
            self.pool.borrow_mut().get_shared_function_reference(factory, "arrowFn", true);

        let mut args = OxcVec::with_capacity_in(3, &allocator);
        args.push(OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Number(f64::from(var_offset)), source_span: None },
            &allocator,
        )));
        args.push(factory_ref);
        args.push(OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("ctx"), source_span: None },
            &allocator,
        )));
        *expr = IrExpression::OutputExpr(Box::new_in(
            utils::create_instruction_call_expr(
                allocator,
                self.core_namespace,
                Identifiers::ARROW_FUNCTION,
                args,
            ),
            &allocator,
        ));
    }
}

/// An `ArrowFunctionReifier` for the operations of a view.
fn arrow_reifier<'a, 'b>(
    allocator: &'a oxc_allocator::Allocator,
    expressions: &'b ExpressionStore<'a>,
    root_xref: XrefId,
    ctx: &ReifyContext<'a>,
    pool: &'b mut ConstantPool<'a>,
    diagnostics: &'b mut Vec<OxcDiagnostic>,
) -> ArrowFunctionReifier<'a, 'b> {
    ArrowFunctionReifier {
        allocator,
        core_namespace: ctx.core_namespace,
        expressions,
        root_xref,
        mode: ctx.mode,
        options: ctx.options,
        pool: RefCell::new(pool),
        diagnostics: RefCell::new(diagnostics),
    }
}

/// Reify a single view's operations to statements (without modifying the view).
fn reify_view_to_stmts<'a>(
    allocator: &'a oxc_allocator::Allocator,
    view: &mut ViewCompilationUnit<'a>,
    expressions: &ExpressionStore<'a>,
    pool: &mut ConstantPool<'a>,
    root_xref: XrefId,
    ctx: &ReifyContext<'a>,
    diagnostics: &mut Vec<OxcDiagnostic>,
) -> (std::vec::Vec<OutputStatement<'a>>, std::vec::Vec<OutputStatement<'a>>) {
    let mut create_stmts = std::vec::Vec::new();
    let mut update_stmts = std::vec::Vec::new();
    let core_namespace = ctx.core_namespace;

    // Each operation's arrow functions are hoisted just before it is reified, and the update
    // operations' after every create operation, as in Angular's `reify`: a `_forTrack` pooled
    // with its `repeaterCreate` comes before the arrow functions of the update operations.
    // Use iter_mut() so we can take ownership of expressions that can't be cloned
    for op in view.create.iter_mut() {
        if !matches!(
            op,
            CreateOp::Listener(_)
                | CreateOp::TwoWayListener(_)
                | CreateOp::Animation(_)
                | CreateOp::AnimationListener(_)
        ) {
            let reifier = arrow_reifier(allocator, expressions, root_xref, ctx, pool, diagnostics);
            transform_expressions_in_create_op(
                op,
                &|expr, _flags| reifier.reify(expr),
                VisitorContextFlag::NONE,
            );
        }
        let stmt = reify_create_op(
            allocator,
            core_namespace,
            op,
            expressions,
            pool,
            root_xref,
            ctx,
            diagnostics,
        );
        if let Some(mut s) = stmt {
            map_instruction(&mut s, create_instruction_span(op));
            create_stmts.push(s);
        }
    }

    {
        let reifier = arrow_reifier(allocator, expressions, root_xref, ctx, pool, diagnostics);
        for op in view.update.iter_mut() {
            let expr = match op {
                UpdateOp::DeferWhen(op) => Some(&op.condition),
                UpdateOp::I18nExpression(op) => Some(&op.expression),
                _ => None,
            };
            if let Some(expr) = expr {
                reject_empty(expr, expressions, &mut reifier.diagnostics.borrow_mut());
            }
            transform_expressions_in_update_op(
                op,
                &|expr, _flags| reifier.reify(expr),
                VisitorContextFlag::NONE,
            );
        }
    }

    // Reify update operations
    for op in view.update.iter() {
        let stmt = reify_update_op(
            &allocator,
            core_namespace,
            op,
            expressions,
            root_xref,
            ctx.mode,
            diagnostics,
            ctx.options,
        );
        if let Some(mut s) = stmt {
            map_instruction(&mut s, update_instruction_span(op, ctx.options));
            update_stmts.push(s);
        }
    }

    (create_stmts, update_stmts)
}

/// Maps the instruction call of a statement to `source_span` of the template.
fn map_instruction(statement: &mut OutputStatement<'_>, source_span: Option<Span>) {
    if source_span.is_some()
        && let OutputStatement::Expression(statement) = statement
        && let OutputExpression::InvokeFunction(call) = &mut statement.expr
    {
        call.source_span = source_span;
    }
}

/// What Angular's `reify` maps the instruction of a create operation to. It has nothing for the
/// operations that are not listed.
fn create_instruction_span(op: &CreateOp<'_>) -> Option<Span> {
    match op {
        CreateOp::ElementStart(op) => op.base.source_span,
        CreateOp::Element(op) => op.base.source_span,
        CreateOp::ElementEnd(op) => op.base.source_span,
        CreateOp::ContainerStart(op) => op.base.source_span,
        CreateOp::Container(op) => op.base.source_span,
        CreateOp::Text(op) => op.base.source_span,
        CreateOp::Template(op) => op.base.source_span,
        CreateOp::Conditional(op) => op.base.source_span,
        CreateOp::ConditionalBranch(op) => op.base.source_span,
        CreateOp::BoundaryCreate(op) => op.base.source_span,
        CreateOp::BoundaryErrorCreate(op) => op.base.source_span,
        CreateOp::RepeaterCreate(op) => op.base.source_span,
        CreateOp::Projection(op) => op.base.source_span,
        CreateOp::DeclareLet(op) => op.base.source_span,
        CreateOp::Listener(op) => op.base.source_span,
        CreateOp::TwoWayListener(op) => op.base.source_span,
        CreateOp::Animation(op) => op.base.source_span,
        CreateOp::AnimationString(op) => op.base.source_span,
        CreateOp::AnimationListener(op) => op.base.source_span,
        CreateOp::ControlCreate(op) => op.base.source_span,
        CreateOp::Defer(op) => op.base.source_span,
        CreateOp::DeferOn(op) => op.base.source_span,
        CreateOp::EnableIncrementalHydrationRuntime(op) => op.base.source_span,
        CreateOp::I18n(op) => op.base.source_span,
        CreateOp::I18nStart(op) => op.base.source_span,
        CreateOp::I18nEnd(op) => op.base.source_span,
        _ => None,
    }
}

/// What Angular's `reify` maps the instruction of an update operation to.
fn update_instruction_span(op: &UpdateOp<'_>, options: ReifyOptions) -> Option<Span> {
    match op {
        // It has nothing for `ɵɵattribute`, unlike for Angular 19's `ɵɵattributeInterpolate1`.
        UpdateOp::Attribute(attribute)
            if options.supports_value_interpolation
                || !matches!(*attribute.expression, IrExpression::Interpolation(_)) =>
        {
            None
        }
        _ => op.source_span(),
    }
}

/// Reify a single create operation to a statement.
fn reify_create_op<'a>(
    allocator: &'a oxc_allocator::Allocator,
    core_namespace: &'a str,
    op: &mut CreateOp<'a>,
    expressions: &ExpressionStore<'a>,
    pool: &mut ConstantPool<'a>,
    root_xref: XrefId,
    ctx: &ReifyContext<'a>,
    diagnostics: &mut Vec<OxcDiagnostic>,
) -> Option<OutputStatement<'a>> {
    let is_dom_only = ctx.mode == TemplateCompilationMode::DomOnly;

    match op {
        CreateOp::ElementStart(elem) => {
            let slot = elem.slot.map(|s| s.0).unwrap_or(0);
            let local_refs_index = elem.local_refs_index;
            if is_dom_only {
                Some(create_dom_element_start_stmt(
                    &allocator,
                    core_namespace,
                    &elem.tag,
                    slot,
                    elem.attributes,
                    local_refs_index,
                ))
            } else {
                Some(create_element_start_stmt(
                    &allocator,
                    core_namespace,
                    &elem.tag,
                    slot,
                    elem.attributes,
                    local_refs_index,
                ))
            }
        }
        CreateOp::Element(elem) => {
            let slot = elem.slot.map(|s| s.0).unwrap_or(0);
            let local_refs_index = elem.local_refs_index;
            if is_dom_only {
                Some(create_dom_element_stmt(
                    &allocator,
                    core_namespace,
                    &elem.tag,
                    slot,
                    elem.attributes,
                    local_refs_index,
                ))
            } else {
                Some(create_element_stmt(
                    &allocator,
                    core_namespace,
                    &elem.tag,
                    slot,
                    elem.attributes,
                    local_refs_index,
                ))
            }
        }
        CreateOp::ElementEnd(_) => {
            if is_dom_only {
                Some(create_dom_element_end_stmt(allocator, core_namespace))
            } else {
                Some(create_element_end_stmt(allocator, core_namespace))
            }
        }
        CreateOp::Text(text) => {
            let slot = text.slot.map(|s| s.0).unwrap_or(0);
            let initial_value = if text.initial_value.as_str().is_empty() {
                None
            } else {
                Some(text.initial_value.as_str())
            };
            Some(create_text_stmt(allocator, core_namespace, slot, initial_value))
        }
        CreateOp::Template(tmpl) => {
            // Look up the function name for this template's embedded view
            let fn_name = ctx.view_fn_names.get(&tmpl.embedded_view).cloned();
            let decls = tmpl.decl_count;
            let vars = tmpl.vars;
            let slot = tmpl.slot.map(|s| s.0).unwrap_or(0);
            let tag = tmpl.tag.as_ref();
            let attributes = tmpl.attributes;
            let local_refs_index = tmpl.local_refs_index;
            // Block templates can't have directives so we can always generate them as DOM-only,
            // in the versions that have the instruction.
            // In DomOnly mode, all templates use domTemplate because there are no directive deps.
            // This matches Angular's reify.ts:
            //   op.templateKind === ir.TemplateKind.Block || unit.job.mode === TemplateCompilationMode.DomOnly
            let is_block = tmpl.template_kind == crate::ir::enums::TemplateKind::Block;
            let use_dom_template = is_dom_only || (is_block && ctx.options.supports_dom_template);
            if use_dom_template {
                Some(create_dom_template_stmt(
                    &allocator,
                    core_namespace,
                    slot,
                    fn_name,
                    decls,
                    vars,
                    tag,
                    attributes,
                    local_refs_index,
                ))
            } else {
                Some(create_template_stmt(
                    &allocator,
                    core_namespace,
                    slot,
                    fn_name,
                    decls,
                    vars,
                    tag,
                    attributes,
                    local_refs_index,
                ))
            }
        }
        CreateOp::Listener(listener) => {
            // Convert handler_ops to statements for the handler function
            let mut handler_stmts = OxcVec::new_in(&allocator);

            // Process handler_ops if present (new approach aligned with Angular)
            // These include Variable ops (e.g., RestoreView) added by save_restore_view phase
            for handler_op in listener.handler_ops.iter() {
                if let UpdateOp::Statement(stmt_op) = handler_op {
                    // Convert WrappedIrNode expressions in the statement to output expressions
                    let converted_stmt = convert_statement_ir_nodes(
                        &allocator,
                        core_namespace,
                        &stmt_op.statement,
                        expressions,
                        root_xref,
                        diagnostics,
                    );
                    handler_stmts.push(converted_stmt);
                } else if let Some(stmt) = reify_update_op(
                    &allocator,
                    core_namespace,
                    handler_op,
                    expressions,
                    root_xref,
                    ctx.mode,
                    diagnostics,
                    ctx.options,
                ) {
                    handler_stmts.push(stmt);
                }
            }

            // Always add handler_expression as a return statement at the end
            // This is the actual event handler logic
            if let Some(handler_expr) = &listener.handler_expression {
                let output_expr = convert_ir_expression(
                    allocator,
                    core_namespace,
                    handler_expr,
                    expressions,
                    root_xref,
                );
                // Use return statement so the handler returns the result
                handler_stmts.push(OutputStatement::Return(Box::new_in(
                    ReturnStatement { value: output_expr, source_span: None },
                    &allocator,
                )));
            }

            // Parse global event target (window, document, body) if present
            let event_target = listener
                .event_target
                .as_ref()
                .and_then(|target| GlobalEventTarget::from_str(target.as_str()));
            if let Some(error) = unknown_event_target_error(listener) {
                diagnostics.push(match listener.base.source_span {
                    Some(span) => error.with_label(span),
                    None => error,
                });
            }
            // Use domListener in DomOnly mode when not a host listener or animation listener
            let use_dom_listener =
                is_dom_only && !listener.host_listener && !listener.is_animation_listener;
            if use_dom_listener {
                Some(create_dom_listener_stmt_with_handler(
                    &allocator,
                    core_namespace,
                    &listener.name,
                    handler_stmts,
                    event_target,
                    listener.handler_fn_name.as_ref(),
                    listener.consumes_dollar_event,
                ))
            } else {
                Some(create_listener_stmt_with_handler(
                    &allocator,
                    core_namespace,
                    &listener.name,
                    handler_stmts,
                    event_target,
                    ctx.options.listener_takes_use_capture,
                    listener.handler_fn_name.as_ref(),
                    listener.consumes_dollar_event,
                ))
            }
        }
        CreateOp::Projection(proj) => {
            let slot = proj.slot.map(|s| s.0).unwrap_or(0);
            let projection_slot_index = proj.projection_slot_index;

            // Get fallback view info if present
            let (fallback_fn_name, fallback_decls, fallback_vars) =
                if let Some(fallback_xref) = proj.fallback {
                    let fn_name = ctx.view_fn_names.get(&fallback_xref).map(|a| a.as_str());
                    let decls = ctx.view_decls.get(&fallback_xref).copied();
                    let vars = ctx.view_vars.get(&fallback_xref).copied();
                    (fn_name, decls, vars)
                } else {
                    (None, None, None)
                };

            // Take ownership of attributes (moves it out of proj)
            let attributes = std::mem::take(&mut proj.attributes);

            Some(create_projection_stmt(
                &allocator,
                core_namespace,
                slot,
                projection_slot_index,
                attributes,
                fallback_fn_name,
                fallback_decls,
                fallback_vars,
            ))
        }
        CreateOp::Container(container) => {
            let slot = container.slot.map(|s| s.0).unwrap_or(0);
            let attributes = container.attributes;
            let local_refs_index = container.local_refs_index;
            if is_dom_only {
                Some(create_dom_container_stmt(
                    allocator,
                    core_namespace,
                    slot,
                    attributes,
                    local_refs_index,
                ))
            } else {
                Some(create_container_stmt(
                    allocator,
                    core_namespace,
                    slot,
                    attributes,
                    local_refs_index,
                ))
            }
        }
        CreateOp::ContainerEnd(_) => {
            if is_dom_only {
                Some(create_dom_container_end_stmt(allocator, core_namespace))
            } else {
                Some(create_container_end_stmt(allocator, core_namespace))
            }
        }
        CreateOp::DeclareLet(decl) => {
            let slot = decl.slot.map(|s| s.0).unwrap_or(0);
            Some(create_declare_let_stmt(allocator, core_namespace, slot))
        }
        CreateOp::Conditional(cond) => {
            // Look up the function name for this branch's view
            let fn_name = ctx.view_fn_names.get(&cond.xref).cloned();
            let slot = cond.slot.map(|s| s.0).unwrap_or(0);
            if ctx.supports_conditional_create {
                // Angular 20+: Emit ɵɵconditionalCreate for the first branch in @if/@switch
                Some(create_conditional_create_stmt(
                    &allocator,
                    core_namespace,
                    slot,
                    fn_name,
                    cond.decls,
                    cond.vars,
                    cond.tag.as_ref(),
                    cond.attributes,
                    cond.local_refs_index,
                ))
            } else {
                // Angular 19: Emit ɵɵtemplate instead (conditionalCreate doesn't exist)
                Some(create_template_stmt(
                    &allocator,
                    core_namespace,
                    slot,
                    fn_name,
                    cond.decls,
                    cond.vars,
                    cond.tag.as_ref(),
                    cond.attributes,
                    cond.local_refs_index,
                ))
            }
        }
        CreateOp::RepeaterCreate(repeater) => {
            // Emit repeaterCreate instruction for @for
            // Look up the function name for the repeater's body view (not xref!)
            let fn_name = ctx.view_fn_names.get(&repeater.body_view).cloned();
            // Look up empty view function name if present
            let empty_fn_name =
                repeater.empty_view.and_then(|ev| ctx.view_fn_names.get(&ev).cloned());
            let slot = repeater.slot.map(|s| s.0).unwrap_or(0);

            // Generate track function if not already set by optimization phase
            // Ported from Angular's reifyTrackBy() in reify.ts
            let track_fn_expr = reify_track_by(
                &allocator,
                core_namespace,
                pool,
                expressions,
                root_xref,
                &repeater.track,
                repeater.track_fn_name.as_ref(),
                repeater.uses_component_instance,
                &mut repeater.track_by_ops,
                diagnostics,
            );

            Some(create_repeater_create_stmt_with_track_expr(
                &allocator,
                core_namespace,
                slot,
                fn_name,
                repeater.decls,
                repeater.vars,
                repeater.tag.as_ref(),
                repeater.attributes,
                track_fn_expr,
                repeater.uses_component_instance,
                empty_fn_name,
                repeater.empty_decl_count,
                repeater.empty_var_count,
                repeater.empty_tag.as_ref(),
                repeater.empty_attributes,
            ))
        }
        CreateOp::Pipe(pipe) => {
            // Emit pipe instruction
            let slot = pipe.slot.map(|s| s.0).unwrap_or(0);
            Some(create_pipe_stmt(allocator, core_namespace, slot, &pipe.name))
        }
        CreateOp::Defer(defer) => {
            // Emit defer instruction for @defer
            let slot = defer.slot.map(|s| s.0).unwrap_or(0);
            // Extract const indices from resolved ConstReference expressions.
            // By this point, Phase 53 (collectConstExpressions) has replaced
            // ConstCollectedExpr with ConstReference(index).
            let loading_config = defer.loading_config.as_ref().and_then(|expr| {
                if let crate::ir::expression::IrExpression::ConstReference(cr) = expr.as_ref() {
                    Some(cr.index)
                } else {
                    None
                }
            });
            let placeholder_config = defer.placeholder_config.as_ref().and_then(|expr| {
                if let crate::ir::expression::IrExpression::ConstReference(cr) = expr.as_ref() {
                    Some(cr.index)
                } else {
                    None
                }
            });
            Some(create_defer_stmt(
                &allocator,
                core_namespace,
                slot,
                defer.main_slot.map(|s| s.0),
                defer.resolver_fn.take(),
                defer.loading_slot.map(|s| s.0),
                defer.placeholder_slot.map(|s| s.0),
                defer.error_slot.map(|s| s.0),
                loading_config,
                placeholder_config,
                defer.flags,
            ))
        }
        CreateOp::DeferOn(defer_on) => {
            if !ctx.options.unresolved_triggers
                && defer_on.modifier != DeferOpModifierKind::Hydrate
                && matches!(
                    defer_on.trigger,
                    DeferTriggerKind::Hover
                        | DeferTriggerKind::Interaction
                        | DeferTriggerKind::Viewport
                )
                && (defer_on.target_slot.is_none() || defer_on.target_slot_view_steps.is_none())
            {
                diagnostics.push(OxcDiagnostic::error(format!(
                    "Slot or view steps not set in trigger reification for trigger kind {}",
                    defer_on.trigger as u32
                )));
            }
            // Emit deferOn instruction based on trigger kind
            let options = defer_on.options.as_ref().map(|expr| {
                convert_ir_expression(allocator, core_namespace, expr, expressions, root_xref)
            });
            Some(create_defer_on_stmt(
                &allocator,
                core_namespace,
                defer_on.trigger,
                defer_on.target_slot.map(|s| s.0),
                defer_on.target_slot_view_steps,
                defer_on.modifier,
                defer_on.delay,
                options,
            ))
        }
        CreateOp::I18nStart(i18n) => {
            // Emit i18nStart instruction
            let slot = i18n.slot.map(|s| s.0).unwrap_or(0);
            Some(create_i18n_start_stmt(
                &allocator,
                core_namespace,
                slot,
                i18n.message_index,
                i18n.sub_template_index,
            ))
        }
        CreateOp::I18n(i18n) => {
            // Emit i18n instruction
            let slot = i18n.slot.map(|s| s.0).unwrap_or(0);
            Some(create_i18n_stmt(
                allocator,
                core_namespace,
                slot,
                i18n.message_index,
                i18n.sub_template_index,
            ))
        }
        CreateOp::I18nEnd(_) => {
            // Emit i18nEnd instruction
            Some(create_i18n_end_stmt(allocator, core_namespace))
        }
        CreateOp::Namespace(ns) => {
            // Emit namespace change instruction
            Some(create_namespace_stmt(allocator, core_namespace, ns.active))
        }
        CreateOp::ProjectionDef(proj_def) => {
            // Emit projectionDef instruction with R3 format def expression
            Some(create_projection_def_stmt_from_expr(
                allocator,
                core_namespace,
                proj_def.def.as_ref(),
            ))
        }
        CreateOp::EnableIncrementalHydrationRuntime(_) => {
            Some(create_enable_incremental_hydration_runtime_stmt(allocator, core_namespace))
        }
        CreateOp::DisableBindings(_) => {
            // Emit disableBindings instruction
            Some(create_disable_bindings_stmt(allocator, core_namespace))
        }
        CreateOp::EnableBindings(_) => {
            // Emit enableBindings instruction
            Some(create_enable_bindings_stmt(allocator, core_namespace))
        }
        CreateOp::TwoWayListener(listener) => {
            // Emit twoWayListener instruction
            // Convert handler_ops to statements for the handler function
            let mut handler_stmts = OxcVec::new_in(&allocator);
            for handler_op in listener.handler_ops.iter() {
                // Handle Statement ops specially to convert WrappedIrNode expressions
                if let UpdateOp::Statement(stmt_op) = handler_op {
                    // Convert WrappedIrNode expressions in the statement to output expressions
                    let converted_stmt = convert_statement_ir_nodes(
                        &allocator,
                        core_namespace,
                        &stmt_op.statement,
                        expressions,
                        root_xref,
                        diagnostics,
                    );
                    handler_stmts.push(converted_stmt);
                } else if let Some(stmt) = reify_update_op(
                    &allocator,
                    core_namespace,
                    handler_op,
                    expressions,
                    root_xref,
                    ctx.mode,
                    diagnostics,
                    ctx.options,
                ) {
                    handler_stmts.push(stmt);
                }
            }
            Some(create_two_way_listener_stmt(
                &allocator,
                core_namespace,
                &listener.name,
                handler_stmts,
                listener.handler_fn_name.as_ref(),
            ))
        }
        CreateOp::AnimationListener(listener) => {
            // Emit ɵɵanimateEnterListener / ɵɵanimateLeaveListener
            let mut handler_stmts = OxcVec::new_in(&allocator);
            for handler_op in listener.handler_ops.iter() {
                if let Some(stmt) = reify_update_op(
                    &allocator,
                    core_namespace,
                    handler_op,
                    expressions,
                    root_xref,
                    ctx.mode,
                    diagnostics,
                    ctx.options,
                ) {
                    handler_stmts.push(stmt);
                }
            }
            Some(create_animation_listener_stmt(
                &allocator,
                core_namespace,
                listener.phase,
                handler_stmts,
                listener.handler_fn_name.as_ref(),
                listener.consumes_dollar_event,
            ))
        }
        CreateOp::AnimationString(anim) => {
            // Emit ɵɵanimateEnter or ɵɵanimateLeave instruction for animation string bindings
            let expr = convert_ir_expression(
                allocator,
                core_namespace,
                &anim.expression,
                expressions,
                root_xref,
            );
            Some(create_animation_string_stmt(allocator, core_namespace, anim.animation_kind, expr))
        }
        CreateOp::Animation(anim) => {
            // Emit ɵɵanimateEnter or ɵɵanimateLeave instruction for animation bindings (Value kind)
            // The handler_ops contain a return statement with the expression
            let mut handler_stmts = OxcVec::new_in(&allocator);
            for handler_op in anim.handler_ops.iter() {
                reject_empty_result(handler_op, expressions, diagnostics);
                if let Some(stmt) = reify_update_op(
                    &allocator,
                    core_namespace,
                    handler_op,
                    expressions,
                    root_xref,
                    ctx.mode,
                    diagnostics,
                    ctx.options,
                ) {
                    handler_stmts.push(stmt);
                }
            }
            Some(create_animation_op_stmt(
                &allocator,
                core_namespace,
                anim.animation_kind,
                handler_stmts,
                anim.handler_fn_name.as_ref(),
            ))
        }
        CreateOp::Variable(var) => {
            // Emit variable declaration with initializer
            // All Variable ops use `const` (StmtModifier::Final), matching Angular's reify.ts
            let value = convert_ir_expression(
                allocator,
                core_namespace,
                &var.initializer,
                expressions,
                root_xref,
            );
            Some(create_variable_decl_stmt_with_value(allocator, &var.name, value))
        }
        CreateOp::ContainerStart(container) => {
            // Emit elementContainerStart instruction
            let slot = container.slot.map(|s| s.0).unwrap_or(0);
            let attributes = container.attributes;
            let local_refs_index = container.local_refs_index;
            if is_dom_only {
                Some(create_dom_container_start_stmt(
                    allocator,
                    core_namespace,
                    slot,
                    attributes,
                    local_refs_index,
                ))
            } else {
                Some(create_container_start_stmt(
                    allocator,
                    core_namespace,
                    slot,
                    attributes,
                    local_refs_index,
                ))
            }
        }
        CreateOp::I18nAttributes(i18n_attrs) => {
            // Emit ɵɵi18nAttributes instruction only if config is set
            if let Some(config_index) = i18n_attrs.i18n_attributes_config {
                use crate::ir::ops::I18nSlotHandle;
                let slot = match i18n_attrs.handle {
                    I18nSlotHandle::Single(slot_id) => slot_id.0,
                    I18nSlotHandle::Range(start, _) => start.0,
                };
                Some(create_i18n_attributes_stmt(allocator, core_namespace, slot, config_index))
            } else {
                None
            }
        }
        CreateOp::ConditionalBranch(branch) => {
            // Look up the function name for this branch's view
            let fn_name = ctx.view_fn_names.get(&branch.xref).cloned();
            let slot = branch.slot.map(|s| s.0).unwrap_or(0);
            if ctx.supports_conditional_create {
                // Angular 20+: Emit ɵɵconditionalBranchCreate for branches after the first
                Some(create_conditional_branch_create_stmt(
                    &allocator,
                    core_namespace,
                    slot,
                    fn_name,
                    branch.decls,
                    branch.vars,
                    branch.tag.as_ref(),
                    branch.attributes,
                    branch.local_refs_index,
                ))
            } else {
                // Angular 19: Emit ɵɵtemplate instead (conditionalBranchCreate doesn't exist)
                Some(create_template_stmt(
                    &allocator,
                    core_namespace,
                    slot,
                    fn_name,
                    branch.decls,
                    branch.vars,
                    branch.tag.as_ref(),
                    branch.attributes,
                    branch.local_refs_index,
                ))
            }
        }
        CreateOp::BoundaryCreate(boundary) => {
            let slot = boundary.slot.map_or(0, |s| s.0);
            Some(create_boundary_create_stmt(allocator, core_namespace, slot))
        }
        CreateOp::BoundaryErrorCreate(error) => {
            // An @error view is a conditional branch without tag, attributes or refs.
            let fn_name = ctx.view_fn_names.get(&error.xref).copied();
            let slot = error.slot.map_or(0, |s| s.0);
            Some(create_conditional_branch_create_stmt(
                allocator,
                core_namespace,
                slot,
                fn_name,
                error.decls,
                error.vars,
                None,
                None,
                None,
            ))
        }
        CreateOp::ControlCreate(_) => {
            // Emit ɵɵcontrolCreate instruction for control binding initialization
            Some(create_control_create_stmt(allocator, core_namespace))
        }
        CreateOp::SourceLocation(op) => {
            // `ɵɵattachSourceLocations(path, [[slot, offset, line, column], ...])`,
            // as Angular's reify builds it from `op.locations`.
            let number = |value: u32| {
                OutputExpression::Literal(Box::new_in(
                    LiteralExpr {
                        value: LiteralValue::Number(f64::from(value)),
                        source_span: None,
                    },
                    &allocator,
                ))
            };
            let mut locations = OxcVec::with_capacity_in(op.locations.len(), &allocator);
            for location in &op.locations {
                let mut entries = OxcVec::with_capacity_in(4, &allocator);
                entries.push(number(location.slot));
                entries.push(number(location.offset));
                entries.push(number(location.line));
                entries.push(number(location.column));
                locations.push(OutputExpression::LiteralArray(Box::new_in(
                    LiteralArrayExpr { entries, source_span: None },
                    &allocator,
                )));
            }
            let mut args = OxcVec::with_capacity_in(2, &allocator);
            args.push(OutputExpression::Literal(Box::new_in(
                LiteralExpr { value: LiteralValue::String(op.template_path), source_span: None },
                &allocator,
            )));
            args.push(OutputExpression::LiteralArray(Box::new_in(
                LiteralArrayExpr { entries: locations, source_span: None },
                &allocator,
            )));
            Some(utils::create_instruction_call_stmt(
                allocator,
                core_namespace,
                Identifiers::ATTACH_SOURCE_LOCATIONS,
                args,
            ))
        }
        // Non-emitting operations
        CreateOp::ListEnd(_)
        | CreateOp::I18nMessage(_)
        | CreateOp::I18nContext(_)
        | CreateOp::IcuStart(_)
        | CreateOp::IcuEnd(_)
        | CreateOp::IcuPlaceholder(_)
        | CreateOp::ExtractedAttribute(_)
        | CreateOp::Statement(_) => None,
    }
}

/// Reify a single update operation to a statement.
fn reify_update_op<'a>(
    allocator: &'a oxc_allocator::Allocator,
    core_namespace: &'a str,
    op: &UpdateOp<'a>,
    expressions: &ExpressionStore<'a>,
    root_xref: XrefId,
    mode: TemplateCompilationMode,
    diagnostics: &mut Vec<OxcDiagnostic>,
    options: ReifyOptions,
) -> Option<OutputStatement<'a>> {
    let is_dom_only = mode == TemplateCompilationMode::DomOnly;
    let ReifyOptions {
        supports_value_interpolation,
        supports_dom_property,
        keeps_trailing_empty_string,
        aria,
        ..
    } = options;

    match op {
        UpdateOp::Property(prop) => {
            // Check if the expression is an interpolation AND we're targeting Angular 19
            // (which uses combined ɵɵpropertyInterpolate* instructions).
            let is_interpolation = matches!(*prop.expression, IrExpression::Interpolation(_));
            let is_animation =
                matches!(prop.binding_kind, BindingKind::LegacyAnimation | BindingKind::Animation);

            if is_interpolation && !supports_value_interpolation {
                // Angular 19: Use ɵɵpropertyInterpolate*("name", s0, v0, s1, ..., [sanitizer])
                let has_extra_args = prop.sanitizer.is_some();
                let (interp_args, expr_count) = reify_interpolation(
                    &allocator,
                    core_namespace,
                    &prop.expression,
                    expressions,
                    root_xref,
                    has_extra_args || keeps_trailing_empty_string,
                );
                Some(create_property_interpolate_stmt(
                    &allocator,
                    core_namespace,
                    &prop.name,
                    interp_args,
                    expr_count,
                    prop.sanitizer.as_ref(),
                ))
            } else {
                // Angular 20+: Use ɵɵproperty("name", ɵɵinterpolate1(...)) or ɵɵproperty("name", expr)
                let expr = convert_ir_expression(
                    allocator,
                    core_namespace,
                    &prop.expression,
                    expressions,
                    root_xref,
                );
                if is_dom_only && !is_animation {
                    if aria == AriaBindings::AriaPrefix && aria.matches(prop.name.as_str()) {
                        let name = aria_attr_name(prop.name.as_str());
                        let name = Ident::from(allocator.alloc_str(&name));
                        Some(create_attribute_stmt_with_expr(
                            allocator,
                            core_namespace,
                            &name,
                            expr,
                            None,
                            None,
                        ))
                    } else if supports_dom_property {
                        Some(create_dom_property_stmt(
                            &allocator,
                            core_namespace,
                            &prop.name,
                            expr,
                            prop.sanitizer.as_ref(),
                        ))
                    } else {
                        Some(create_host_property_stmt(
                            &allocator,
                            core_namespace,
                            &prop.name,
                            expr,
                            prop.sanitizer.as_ref(),
                        ))
                    }
                } else if aria.matches(prop.name.as_str()) {
                    Some(create_aria_property_stmt(allocator, core_namespace, &prop.name, expr))
                } else {
                    Some(create_property_stmt_with_expr(
                        &allocator,
                        core_namespace,
                        &prop.name,
                        expr,
                        prop.sanitizer.as_ref(),
                    ))
                }
            }
        }
        UpdateOp::InterpolateText(interp) => {
            // Handle multiple interpolations like "{{a}} and {{b}}"
            let (args, expr_count) = reify_interpolation(
                &allocator,
                core_namespace,
                &interp.interpolation,
                expressions,
                root_xref,
                keeps_trailing_empty_string,
            );
            Some(create_text_interpolate_stmt_with_args(
                allocator,
                core_namespace,
                args,
                expr_count,
            ))
        }
        UpdateOp::Binding(binding) => {
            let expr = convert_ir_expression(
                allocator,
                core_namespace,
                &binding.expression,
                expressions,
                root_xref,
            );
            Some(create_binding_stmt_with_expr(allocator, core_namespace, &binding.name, expr))
        }
        UpdateOp::StyleProp(style) => {
            // The name was split in html_to_r3 or the host style phase:
            // `[style.style.w]` binds `style` (unit `w`), host
            // `[style.style.a.b]` binds `style.a`.
            let name = style.name;
            let is_interpolation = matches!(*style.expression, IrExpression::Interpolation(_));

            if is_interpolation && !supports_value_interpolation {
                // Angular 19: Use ɵɵstylePropInterpolate*("name", s0, v0, s1, ..., [unit])
                let has_extra_args = style.unit.is_some();
                let (interp_args, expr_count) = reify_interpolation(
                    &allocator,
                    core_namespace,
                    &style.expression,
                    expressions,
                    root_xref,
                    has_extra_args || keeps_trailing_empty_string,
                );
                Some(create_style_prop_interpolate_stmt(
                    &allocator,
                    core_namespace,
                    &name,
                    interp_args,
                    expr_count,
                    style.unit.as_ref(),
                ))
            } else {
                // Angular 20+: Use ɵɵstyleProp("name", ɵɵinterpolate1(...), [unit])
                let expr = convert_ir_expression(
                    allocator,
                    core_namespace,
                    &style.expression,
                    expressions,
                    root_xref,
                );
                Some(create_style_prop_stmt_with_expr(
                    allocator,
                    core_namespace,
                    &name,
                    expr,
                    style.unit.as_ref(),
                ))
            }
        }
        UpdateOp::ClassProp(class) => {
            let expr = convert_ir_expression(
                allocator,
                core_namespace,
                &class.expression,
                expressions,
                root_xref,
            );
            // Already split: `[class.class.x]` binds `class.x`.
            let name = class.name;
            Some(create_class_prop_stmt_with_expr(allocator, core_namespace, &name, expr))
        }
        UpdateOp::Attribute(attr) => {
            // Already split: `[attr.attr.x]` binds `attr.x`.
            let name = attr.name;
            let is_interpolation = matches!(*attr.expression, IrExpression::Interpolation(_));

            if is_interpolation && !supports_value_interpolation {
                // Angular 19: Use ɵɵattributeInterpolate*("name", s0, v0, s1, ..., [sanitizer]).
                // It takes no namespace.
                let has_extra_args = attr.sanitizer.is_some();
                let (interp_args, expr_count) = reify_interpolation(
                    &allocator,
                    core_namespace,
                    &attr.expression,
                    expressions,
                    root_xref,
                    has_extra_args || keeps_trailing_empty_string,
                );
                Some(create_attribute_interpolate_stmt(
                    &allocator,
                    core_namespace,
                    &name,
                    interp_args,
                    expr_count,
                    attr.sanitizer.as_ref(),
                ))
            } else {
                // Angular 20+: Use ɵɵattribute("name", ɵɵinterpolate1(...))
                let expr = convert_ir_expression(
                    allocator,
                    core_namespace,
                    &attr.expression,
                    expressions,
                    root_xref,
                );
                Some(create_attribute_stmt_with_expr(
                    &allocator,
                    core_namespace,
                    &name,
                    expr,
                    attr.sanitizer.as_ref(),
                    attr.namespace.as_ref(),
                ))
            }
        }
        UpdateOp::Advance(adv) => Some(create_advance_stmt(allocator, core_namespace, adv.delta)),
        UpdateOp::StoreLet(store) => {
            // StoreLet as an update op should have been converted to a StoreLet expression
            // during the store_let_optimization phase. If it reaches reify, it's a compiler bug.
            // This matches Angular's behavior which throws: "AssertionError: unexpected storeLet"
            diagnostics.push(OxcDiagnostic::error(format!(
                "AssertionError: unexpected storeLet {}",
                store.declared_name
            )));
            None
        }
        UpdateOp::TwoWayProperty(twp) => {
            let expr = convert_ir_expression(
                allocator,
                core_namespace,
                &twp.expression,
                expressions,
                root_xref,
            );
            Some(create_two_way_property_stmt(
                allocator,
                core_namespace,
                &twp.name,
                expr,
                twp.sanitizer.as_ref(),
            ))
        }
        UpdateOp::Repeater(rep) => {
            let expr = convert_ir_expression(
                allocator,
                core_namespace,
                &rep.collection,
                expressions,
                root_xref,
            );
            Some(create_repeater_stmt(allocator, core_namespace, expr))
        }
        UpdateOp::Conditional(cond) => {
            // Use processed expression (built by conditionals phase).
            // Angular asserts that processed is always set by this point
            // (throws "Conditional test was not set." in reify.ts:698).
            let expr = if let Some(ref processed) = cond.processed {
                convert_ir_expression(allocator, core_namespace, processed, expressions, root_xref)
            } else {
                diagnostics.push(OxcDiagnostic::error("Conditional test was not set."));
                return None;
            };
            let context_value = cond.context_value.as_ref().map(|cv| {
                convert_ir_expression(allocator, core_namespace, cv, expressions, root_xref)
            });
            Some(create_conditional_update_stmt(allocator, core_namespace, expr, context_value))
        }
        UpdateOp::Boundary(boundary) => {
            let Some(ref processed) = boundary.processed else {
                diagnostics.push(OxcDiagnostic::error("Boundary test was not set."));
                return None;
            };
            let (Some(slot), Some(primary_slot)) =
                (boundary.target_slot, boundary.guarded.target_slot.slot)
            else {
                diagnostics
                    .push(OxcDiagnostic::error("AssertionError: Boundary target slot not found"));
                return None;
            };
            let expr =
                convert_ir_expression(allocator, core_namespace, processed, expressions, root_xref);
            Some(create_boundary_update_stmt(
                allocator,
                core_namespace,
                slot.0,
                expr,
                primary_slot.0,
            ))
        }
        UpdateOp::StyleMap(style) => {
            let is_interpolation = matches!(*style.expression, IrExpression::Interpolation(_));

            if is_interpolation && !supports_value_interpolation {
                // Angular 19: Use ɵɵstyleMapInterpolate*(s0, v0, s1, ...)
                let (interp_args, expr_count) = reify_interpolation(
                    &allocator,
                    core_namespace,
                    &style.expression,
                    expressions,
                    root_xref,
                    keeps_trailing_empty_string,
                );
                Some(create_style_map_interpolate_stmt(
                    allocator,
                    core_namespace,
                    interp_args,
                    expr_count,
                ))
            } else {
                // Angular 20+: Use ɵɵstyleMap(ɵɵinterpolate1(...))
                let expr = convert_ir_expression(
                    allocator,
                    core_namespace,
                    &style.expression,
                    expressions,
                    root_xref,
                );
                Some(create_style_map_stmt(allocator, core_namespace, expr))
            }
        }
        UpdateOp::ClassMap(class) => {
            let is_interpolation = matches!(*class.expression, IrExpression::Interpolation(_));

            if is_interpolation && !supports_value_interpolation {
                // Angular 19: Use ɵɵclassMapInterpolate*(s0, v0, s1, ...)
                let (interp_args, expr_count) = reify_interpolation(
                    &allocator,
                    core_namespace,
                    &class.expression,
                    expressions,
                    root_xref,
                    keeps_trailing_empty_string,
                );
                Some(create_class_map_interpolate_stmt(
                    allocator,
                    core_namespace,
                    interp_args,
                    expr_count,
                ))
            } else {
                // Angular 20+: Use ɵɵclassMap(ɵɵinterpolate1(...))
                let expr = convert_ir_expression(
                    allocator,
                    core_namespace,
                    &class.expression,
                    expressions,
                    root_xref,
                );
                Some(create_class_map_stmt(allocator, core_namespace, expr))
            }
        }
        UpdateOp::DomProperty(prop) => {
            let expr = convert_ir_expression(
                allocator,
                core_namespace,
                &prop.expression,
                expressions,
                root_xref,
            );
            // Animation bindings use syntheticHostProperty instead of domProperty
            // Matches Angular's reify.ts lines 662-675
            let is_animation =
                matches!(prop.binding_kind, BindingKind::LegacyAnimation | BindingKind::Animation);
            if is_animation {
                Some(create_animation_stmt(allocator, core_namespace, &prop.name, expr))
            } else if supports_dom_property {
                Some(create_dom_property_stmt(
                    allocator,
                    core_namespace,
                    &prop.name,
                    expr,
                    prop.sanitizer.as_ref(),
                ))
            } else {
                // Angular 19: Use ɵɵhostProperty instead of ɵɵdomProperty
                Some(create_host_property_stmt(
                    &allocator,
                    core_namespace,
                    &prop.name,
                    expr,
                    prop.sanitizer.as_ref(),
                ))
            }
        }
        UpdateOp::I18nExpression(i18n) => {
            let expr = convert_ir_expression(
                allocator,
                core_namespace,
                &i18n.expression,
                expressions,
                root_xref,
            );
            Some(create_i18n_exp_stmt(allocator, core_namespace, expr))
        }
        UpdateOp::I18nApply(i18n) => {
            // Use the slot from handle, matching Angular's reify.ts line 648:
            // `ng.i18nApply(op.handle.slot!, op.sourceSpan)`
            let slot = match i18n.handle {
                crate::ir::ops::I18nSlotHandle::Single(slot_id) => slot_id.0,
                crate::ir::ops::I18nSlotHandle::Range(start, _) => start.0,
            };
            Some(create_i18n_apply_stmt(allocator, core_namespace, slot))
        }
        UpdateOp::AnimationBinding(anim) => {
            let expr = convert_ir_expression(
                allocator,
                core_namespace,
                &anim.expression,
                expressions,
                root_xref,
            );
            Some(create_animation_binding_stmt(allocator, core_namespace, &anim.name, expr))
        }
        UpdateOp::Control(control) => {
            let mut args = OxcVec::new_in(&allocator);
            if control.arguments != ControlArguments::None {
                args.push(convert_ir_expression(
                    allocator,
                    core_namespace,
                    &control.expression,
                    expressions,
                    root_xref,
                ));
            }
            if control.arguments == ControlArguments::ValueAndName {
                args.push(OutputExpression::Literal(oxc_allocator::Box::new_in(
                    LiteralExpr { value: LiteralValue::String(control.name), source_span: None },
                    &allocator,
                )));
            }
            Some(create_control_stmt(allocator, core_namespace, args))
        }
        UpdateOp::Variable(var) => {
            // Emit variable declaration with initializer for update phase
            // All Variable ops use `const` (StmtModifier::Final), matching Angular's reify.ts
            let value = convert_ir_expression(
                allocator,
                core_namespace,
                &var.initializer,
                expressions,
                root_xref,
            );
            Some(create_variable_decl_stmt_with_value(allocator, &var.name, value))
        }
        UpdateOp::DeferWhen(defer_when) => {
            // Emit deferWhen runtime instruction with condition
            let expr = convert_ir_expression(
                allocator,
                core_namespace,
                &defer_when.condition,
                expressions,
                root_xref,
            );
            Some(create_defer_when_stmt(allocator, core_namespace, defer_when.modifier, expr))
        }
        // Non-emitting or already handled operations
        UpdateOp::ListEnd(_) => None,
        // Statement ops contain pre-built OutputStatements (e.g., temp variable declarations,
        // or side-effectful expressions from variable optimization).
        // These may contain WrappedIrNode expressions that need to be converted.
        UpdateOp::Statement(stmt_op) => Some(convert_statement_ir_nodes(
            &allocator,
            core_namespace,
            &stmt_op.statement,
            expressions,
            root_xref,
            diagnostics,
        )),
    }
}

/// Reify an interpolation expression to arguments for textInterpolate.
/// Converts an IR interpolation expression to a flat list of interleaved string/expression args.
///
/// When `keep_trailing_empty` is true, a trailing empty string is kept: extra args
/// (sanitizer, unit) follow it, or the version keeps it (before v20.0.0-next.2). When
/// false, it is dropped (the Angular runtime defaults it to "").
fn reify_interpolation<'a>(
    allocator: &'a oxc_allocator::Allocator,
    core_namespace: &'a str,
    interpolation: &IrExpression<'a>,
    expressions: &ExpressionStore<'a>,
    root_xref: XrefId,
    keep_trailing_empty: bool,
) -> (OxcVec<'a, OutputExpression<'a>>, usize) {
    match interpolation {
        IrExpression::Interpolation(ir_interp) => {
            // Direct IR interpolation - interleave strings and expressions
            let expr_count = ir_interp.expressions.len();
            let mut args = OxcVec::new_in(&allocator);

            // For single expression with empty surrounding strings, use simple form
            if expr_count == 1 && ir_interp.strings.iter().all(|s| s.is_empty()) {
                args.push(convert_ir_expression(
                    &allocator,
                    core_namespace,
                    &ir_interp.expressions[0],
                    expressions,
                    root_xref,
                ));
            } else {
                for (i, expr) in ir_interp.expressions.iter().enumerate() {
                    if i < ir_interp.strings.len() {
                        args.push(OutputExpression::Literal(Box::new_in(
                            LiteralExpr {
                                value: LiteralValue::String(ir_interp.strings[i].clone()),
                                source_span: None,
                            },
                            &allocator,
                        )));
                    }
                    args.push(convert_ir_expression(
                        allocator,
                        core_namespace,
                        expr,
                        expressions,
                        root_xref,
                    ));
                }
                if ir_interp.strings.len() > ir_interp.expressions.len() {
                    if let Some(trailing) = ir_interp.strings.last() {
                        // Drop a trailing empty string unless extra args (sanitizer, unit)
                        // follow it, or the version keeps it (before v20.0.0-next.2).
                        if !trailing.is_empty() || keep_trailing_empty {
                            args.push(OutputExpression::Literal(Box::new_in(
                                LiteralExpr {
                                    value: LiteralValue::String(trailing.clone()),
                                    source_span: None,
                                },
                                &allocator,
                            )));
                        }
                    }
                }
            }
            (args, expr_count)
        }
        IrExpression::ExpressionRef(id) => {
            // Look up the stored AngularExpression
            let angular_expr = expressions.get(*id);
            if let AngularExpression::Interpolation(ang_interp) = angular_expr {
                // Angular interpolation - interleave strings and expressions
                let expr_count = ang_interp.expressions.len();
                let mut args = OxcVec::new_in(&allocator);

                // For single expression with empty surrounding strings, use simple form
                if expr_count == 1 && ang_interp.strings.iter().all(|s| s.is_empty()) {
                    args.push(convert_angular_expression(
                        &allocator,
                        &ang_interp.expressions[0],
                        root_xref,
                    ));
                } else {
                    for (i, expr) in ang_interp.expressions.iter().enumerate() {
                        if i < ang_interp.strings.len() {
                            args.push(OutputExpression::Literal(Box::new_in(
                                LiteralExpr {
                                    value: LiteralValue::String(ang_interp.strings[i].clone()),
                                    source_span: None,
                                },
                                &allocator,
                            )));
                        }
                        args.push(convert_angular_expression(allocator, expr, root_xref));
                    }
                    if ang_interp.strings.len() > ang_interp.expressions.len() {
                        if let Some(trailing) = ang_interp.strings.last() {
                            if !trailing.is_empty() || keep_trailing_empty {
                                args.push(OutputExpression::Literal(Box::new_in(
                                    LiteralExpr {
                                        value: LiteralValue::String(trailing.clone()),
                                        source_span: None,
                                    },
                                    &allocator,
                                )));
                            }
                        }
                    }
                }
                (args, expr_count)
            } else {
                // Not an interpolation - convert as single expression
                let mut args = OxcVec::new_in(&allocator);
                args.push(convert_angular_expression(allocator, angular_expr, root_xref));
                (args, 1)
            }
        }
        _ => {
            // Other expression types - convert directly
            let mut args = OxcVec::new_in(&allocator);
            args.push(convert_ir_expression(
                allocator,
                core_namespace,
                interpolation,
                expressions,
                root_xref,
            ));
            (args, 1)
        }
    }
}

/// Reifies IR expressions to Output AST for host binding compilation.
///
/// This is the host binding version that works with HostBindingCompilationJob.
/// Host bindings are simpler than templates - they don't have element creation,
/// just property/attribute bindings and event listeners.
pub fn reify_host(job: &mut HostBindingCompilationJob<'_>) {
    let allocator = job.allocator;
    let root_xref = job.root.xref;
    let options = ReifyOptions::new(job.angular_version);
    let core_namespace = job.core_namespace.as_str();
    let mut diagnostics = Vec::new();

    // Hoist arrow functions before the operations that contain them are reified.
    {
        let reifier = ArrowFunctionReifier {
            allocator,
            core_namespace,
            expressions: &job.expressions,
            root_xref,
            mode: TemplateCompilationMode::Full,
            options,
            pool: RefCell::new(&mut job.pool),
            diagnostics: RefCell::new(&mut diagnostics),
        };
        for op in job.root.update.iter_mut() {
            transform_expressions_in_update_op(
                op,
                &|expr, _flags| {
                    reject_empty(expr, &job.expressions, &mut reifier.diagnostics.borrow_mut());
                    reifier.reify(expr);
                },
                VisitorContextFlag::NONE,
            );
        }
    }

    // Reify create operations (listeners)
    for op in job.root.create.iter() {
        let stmt = reify_host_create_op(
            &allocator,
            core_namespace,
            op,
            &job.expressions,
            root_xref,
            &mut diagnostics,
            options,
        );
        if let Some(mut s) = stmt {
            map_instruction(&mut s, create_instruction_span(op));
            job.root.create_statements.push(s);
        }
    }

    // Reify update operations (property bindings)
    // Host bindings use Full mode (not DomOnly)
    // In v20.2.0-next.2 to v20.3.2 and v21.0.0-next.0 to next.4, an `aria*`
    // DOM property is written as `ɵɵattribute(ariaAttrName(name), expr)` in
    // its own place (Angular's `reifyDomProperty`).
    let aria_properties_as_attributes =
        job.angular_version.is_some_and(|v| v.reifies_host_aria_properties_as_attributes());
    for op in job.root.update.iter() {
        if aria_properties_as_attributes
            && let UpdateOp::DomProperty(prop) = op
            && !matches!(prop.binding_kind, BindingKind::LegacyAnimation | BindingKind::Animation)
            && is_aria_property(prop.name.as_str())
        {
            let expr = convert_ir_expression(
                allocator,
                core_namespace,
                &prop.expression,
                &job.expressions,
                root_xref,
            );
            let name = Ident::from(allocator.alloc_str(&aria_attr_name(prop.name.as_str())));
            job.root.update_statements.push(create_attribute_stmt_with_expr(
                allocator,
                core_namespace,
                &name,
                expr,
                None,
                None,
            ));
            continue;
        }
        let stmt = reify_update_op(
            &allocator,
            core_namespace,
            op,
            &job.expressions,
            root_xref,
            TemplateCompilationMode::Full,
            &mut diagnostics,
            options,
        );
        if let Some(mut s) = stmt {
            map_instruction(&mut s, update_instruction_span(op, options));
            job.root.update_statements.push(s);
        }
    }

    job.diagnostics.extend(diagnostics);
}

/// Reify a single create operation for host bindings.
fn reify_host_create_op<'a>(
    allocator: &'a oxc_allocator::Allocator,
    core_namespace: &'a str,
    op: &CreateOp<'a>,
    expressions: &ExpressionStore<'a>,
    root_xref: XrefId,
    diagnostics: &mut Vec<OxcDiagnostic>,
    options: ReifyOptions,
) -> Option<OutputStatement<'a>> {
    match op {
        CreateOp::Listener(listener) => {
            // Convert handler_ops to statements for the handler function
            let mut handler_stmts = OxcVec::new_in(&allocator);
            for handler_op in listener.handler_ops.iter() {
                // Host bindings use Full mode (not DomOnly)
                if let UpdateOp::Statement(stmt_op) = handler_op {
                    // Convert WrappedIrNode expressions in the statement to output expressions
                    let converted_stmt = convert_statement_ir_nodes(
                        &allocator,
                        core_namespace,
                        &stmt_op.statement,
                        expressions,
                        root_xref,
                        diagnostics,
                    );
                    handler_stmts.push(converted_stmt);
                } else if let Some(stmt) = reify_update_op(
                    &allocator,
                    core_namespace,
                    handler_op,
                    expressions,
                    root_xref,
                    TemplateCompilationMode::Full,
                    diagnostics,
                    options,
                ) {
                    handler_stmts.push(stmt);
                }
            }

            // Add handler_expression as a return statement at the end
            // This is the actual event handler logic
            if let Some(handler_expr) = &listener.handler_expression {
                let output_expr = convert_ir_expression(
                    allocator,
                    core_namespace,
                    handler_expr,
                    expressions,
                    root_xref,
                );
                // Use return statement so the handler returns the result
                handler_stmts.push(OutputStatement::Return(Box::new_in(
                    ReturnStatement { value: output_expr, source_span: None },
                    &allocator,
                )));
            }

            // Parse global event target (window, document, body) if present
            let event_target = listener
                .event_target
                .as_ref()
                .and_then(|target| GlobalEventTarget::from_str(target.as_str()));
            // Without a label: the listener has no position here.
            diagnostics.extend(unknown_event_target_error(listener));

            // LegacyAnimation host listeners (from @HostListener('@trigger.phase') or
            // host: { '(@trigger.phase)': '...' }) must use ɵɵsyntheticHostListener so
            // Angular's animation renderer handles them. Matches TypeScript:
            //   syntheticHost = op.hostListener && op.isLegacyAnimationListener
            let is_synthetic_host = listener.host_listener && listener.is_legacy_animation();
            if is_synthetic_host {
                Some(create_synthetic_host_listener_stmt(
                    &allocator,
                    core_namespace,
                    &listener.name,
                    handler_stmts,
                    listener.handler_fn_name.as_ref(),
                    listener.consumes_dollar_event,
                ))
            } else {
                Some(create_listener_stmt_with_handler(
                    &allocator,
                    core_namespace,
                    &listener.name,
                    handler_stmts,
                    event_target,
                    options.listener_takes_use_capture,
                    listener.handler_fn_name.as_ref(),
                    listener.consumes_dollar_event,
                ))
            }
        }
        CreateOp::AnimationListener(listener) => {
            // Emit ɵɵanimateEnterListener / ɵɵanimateLeaveListener
            let mut handler_stmts = OxcVec::new_in(&allocator);
            for handler_op in listener.handler_ops.iter() {
                // Host bindings use Full mode (not DomOnly)
                if let Some(stmt) = reify_update_op(
                    &allocator,
                    core_namespace,
                    handler_op,
                    expressions,
                    root_xref,
                    TemplateCompilationMode::Full,
                    diagnostics,
                    options,
                ) {
                    handler_stmts.push(stmt);
                }
            }
            Some(create_animation_listener_stmt(
                &allocator,
                core_namespace,
                listener.phase,
                handler_stmts,
                listener.handler_fn_name.as_ref(),
                listener.consumes_dollar_event,
            ))
        }
        CreateOp::AnimationString(anim) => {
            // Emit ɵɵanimateEnter or ɵɵanimateLeave for a static `animate.enter` / `animate.leave`
            let expr = convert_ir_expression(
                allocator,
                core_namespace,
                &anim.expression,
                expressions,
                root_xref,
            );
            Some(create_animation_string_stmt(allocator, core_namespace, anim.animation_kind, expr))
        }
        CreateOp::Animation(anim) => {
            // Emit ɵɵanimateEnter / ɵɵanimateLeave with a callback for `[animate.*]`
            // host bindings (Angular reify.ts: `ng.animation(op.animationKind, ...)`).
            let mut handler_stmts = OxcVec::new_in(&allocator);
            for handler_op in anim.handler_ops.iter() {
                reject_empty_result(handler_op, expressions, diagnostics);
                // Host bindings use Full mode (not DomOnly)
                if let Some(stmt) = reify_update_op(
                    &allocator,
                    core_namespace,
                    handler_op,
                    expressions,
                    root_xref,
                    TemplateCompilationMode::Full,
                    diagnostics,
                    options,
                ) {
                    handler_stmts.push(stmt);
                }
            }
            Some(create_animation_op_stmt(
                &allocator,
                core_namespace,
                anim.animation_kind,
                handler_stmts,
                anim.handler_fn_name.as_ref(),
            ))
        }
        // ExtractedAttribute ops are handled separately for hostAttrs
        CreateOp::ExtractedAttribute(_) => None,
        // Other create ops are not relevant for host bindings
        _ => None,
    }
}

/// Reifies the tracking expression of a RepeaterCreateOp.
///
/// If the track function was already set by the optimization phase (e.g., for
/// `track $index` -> `ɵɵrepeaterTrackByIndex`), returns a reference to that.
/// Otherwise, generates a track function with params ($index, $item) and
/// the track expression as the body, registers it with the constant pool,
/// and returns the function reference.
///
/// When `track_by_ops` is `Some`, the ops are reified into statements and assembled
/// into a function body. This handles cases where the track expression needs additional
/// context variable declarations (e.g., `nextContext()` calls for outer-scope access).
///
/// Ported from Angular's `reifyTrackBy()` in `reify.ts`.
#[allow(clippy::too_many_arguments)]
fn reify_track_by<'a>(
    allocator: &'a oxc_allocator::Allocator,
    core_namespace: &'a str,
    pool: &mut ConstantPool<'a>,
    expressions: &ExpressionStore<'a>,
    root_xref: XrefId,
    track: &IrExpression<'a>,
    track_fn_name: Option<&Ident<'a>>,
    uses_component_instance: bool,
    track_by_ops: &mut Option<oxc_allocator::Vec<'a, UpdateOp<'a>>>,
    diagnostics: &mut Vec<OxcDiagnostic>,
) -> OutputExpression<'a> {
    // If the tracking function was already set by optimization phase, return a reference to it
    if let Some(fn_name) = track_fn_name {
        // Angular runtime functions (starting with ɵɵ) need the i0. namespace prefix
        if fn_name.starts_with("ɵɵ") {
            return OutputExpression::ReadProp(Box::new_in(
                ReadPropExpr {
                    receiver: Box::new_in(
                        OutputExpression::ReadVar(Box::new_in(
                            ReadVarExpr { name: Ident::from(core_namespace), source_span: None },
                            &allocator,
                        )),
                        &allocator,
                    ),
                    name: fn_name.clone(),
                    optional: false,
                    source_span: None,
                },
                &allocator,
            ));
        }
        // Handle property access like "ctx.trackByFn" or "componentInstance().fn"
        if let Some(dot_pos) = fn_name.find('.') {
            // Allocate the parts into the arena first
            let receiver_name_str = allocator.alloc_str(&fn_name[..dot_pos]);
            let prop_name_str = allocator.alloc_str(&fn_name[dot_pos + 1..]);
            let receiver_name = Ident::from(receiver_name_str);
            let prop_name = Ident::from(prop_name_str);

            // Check if receiver ends with "()" indicating a function call
            if receiver_name.ends_with("()") {
                // componentInstance().fn pattern
                let call_name =
                    Ident::from(allocator.alloc_str(&receiver_name[..receiver_name.len() - 2]));
                return OutputExpression::ReadProp(Box::new_in(
                    ReadPropExpr {
                        receiver: Box::new_in(
                            OutputExpression::InvokeFunction(Box::new_in(
                                InvokeFunctionExpr {
                                    fn_expr: Box::new_in(
                                        OutputExpression::ReadProp(Box::new_in(
                                            ReadPropExpr {
                                                receiver: Box::new_in(
                                                    OutputExpression::ReadVar(Box::new_in(
                                                        ReadVarExpr {
                                                            name: Ident::from(core_namespace),
                                                            source_span: None,
                                                        },
                                                        &allocator,
                                                    )),
                                                    &allocator,
                                                ),
                                                name: call_name,
                                                optional: false,
                                                source_span: None,
                                            },
                                            &allocator,
                                        )),
                                        &allocator,
                                    ),
                                    args: OxcVec::new_in(&allocator),
                                    pure: false,
                                    optional: false,
                                    source_span: None,
                                },
                                &allocator,
                            )),
                            &allocator,
                        ),
                        name: prop_name,
                        optional: false,
                        source_span: None,
                    },
                    &allocator,
                ));
            }
            // Simple property access like "ctx.trackByFn"
            return OutputExpression::ReadProp(Box::new_in(
                ReadPropExpr {
                    receiver: Box::new_in(
                        OutputExpression::ReadVar(Box::new_in(
                            ReadVarExpr { name: receiver_name, source_span: None },
                            &allocator,
                        )),
                        &allocator,
                    ),
                    name: prop_name,
                    optional: false,
                    source_span: None,
                },
                &allocator,
            ));
        }
        return OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: fn_name.clone(), source_span: None },
            &allocator,
        ));
    }

    // Create the track function with params ($index, $item)
    let mut params = OxcVec::with_capacity_in(2, &allocator);
    params.push(FnParam { name: Ident::from("$index") });
    params.push(FnParam { name: Ident::from("$item") });

    let fn_expr = if let Some(track_ops) = track_by_ops {
        // Complex case: track_by_ops is present (set by track_fn_optimization phase).
        // This happens when the track expression needs additional ops like context
        // variable declarations (e.g., `const group_r2 = nextContext().$implicit`).
        //
        // Ported from Angular's reify.ts lines 884-904:
        //   reifyUpdateOperations(unit, op.trackByOps);
        //   const statements = [...]; // from trackByOps
        //   fn = op.usesComponentInstance || statements.length !== 1 || !(statements[0] instanceof ReturnStatement)
        //     ? o.fn(params, statements)
        //     : o.arrowFn(params, statements[0].value);

        // Reify each op in track_by_ops into output statements
        let mut statements = OxcVec::new_in(&allocator);
        for track_op in track_ops.iter() {
            // Track-by functions don't contain property/attribute interpolation,
            // so version flags don't matter here.
            if let Some(stmt) = reify_update_op(
                &allocator,
                core_namespace,
                track_op,
                expressions,
                root_xref,
                TemplateCompilationMode::Full,
                diagnostics,
                ReifyOptions::new(None),
            ) {
                statements.push(stmt);
            }
        }

        // Determine whether to use function or arrow:
        // Angular uses function when:
        //   - usesComponentInstance is true, OR
        //   - there are multiple statements, OR
        //   - the single statement is not a ReturnStatement
        let use_function = uses_component_instance
            || statements.len() != 1
            || !matches!(statements.first(), Some(OutputStatement::Return(_)));

        if use_function {
            // The type of `this` is not declared.
            if matches!(statements.last(), Some(OutputStatement::Return(_))) {
                let last = statements.len() - 1;
                statements.insert(last, OutputStatement::TsIgnore);
            }
            OutputExpression::Function(Box::new_in(
                FunctionExpr { name: None, params, statements, source_span: None },
                &allocator,
            ))
        } else {
            // Single return statement → extract value for arrow function body
            // Clone the return value since we can't move out of the Box
            let return_value = if let Some(OutputStatement::Return(ret)) = statements.first() {
                ret.value.clone_in(allocator)
            } else {
                // The condition at line 1331 guarantees a single Return statement here.
                // Fall back to function expression if the invariant is somehow violated.
                diagnostics.push(OxcDiagnostic::error(
                    "Expected single Return statement for arrow function conversion",
                ));
                return OutputExpression::Function(Box::new_in(
                    FunctionExpr { name: None, params, statements, source_span: None },
                    &allocator,
                ));
            };

            OutputExpression::ArrowFunction(Box::new_in(
                ArrowFunctionExpr {
                    params,
                    body: ArrowFunctionBody::Expression(Box::new_in(return_value, &allocator)),
                    source_span: None,
                },
                &allocator,
            ))
        }
    } else {
        // Simple case: no track_by_ops. Wrap the raw track expression.
        // Ported from Angular's reify.ts lines 878-883:
        //   fn = op.usesComponentInstance
        //     ? o.fn(params, [new o.ReturnStatement(op.track)])
        //     : o.arrowFn(params, op.track);
        let track_body =
            convert_ir_expression(allocator, core_namespace, track, expressions, root_xref);

        if uses_component_instance {
            let mut stmts = OxcVec::with_capacity_in(1, &allocator);
            stmts.push(OutputStatement::Return(Box::new_in(
                ReturnStatement { value: track_body, source_span: None },
                &allocator,
            )));

            OutputExpression::Function(Box::new_in(
                FunctionExpr { name: None, params, statements: stmts, source_span: None },
                &allocator,
            ))
        } else {
            OutputExpression::ArrowFunction(Box::new_in(
                ArrowFunctionExpr {
                    params,
                    body: ArrowFunctionBody::Expression(Box::new_in(track_body, &allocator)),
                    source_span: None,
                },
                &allocator,
            ))
        }
    };

    // Register with constant pool as a shared function
    // This matches Angular TypeScript: op.trackByFn = unit.job.pool.getSharedFunctionReference(fn, '_forTrack')
    pool.get_shared_function_reference(fn_expr, "_forTrack", true)
}
