//! Ported from `@angular/compiler`, `src/typecheck/ops/expression.ts`.

use oxc_angular_binder::changes::Change;
use oxc_angular_binder::t2_api::TemplateEntity;
use oxc_angular_compiler::AngularExpression;
use oxc_angular_compiler::ast::expression::{AbsoluteSourceSpan, BindingPipe, PropertyRead};
use oxc_angular_compiler::ast::r3::{R3ForLoopBlock, R3LetDeclaration};
use oxc_angular_compiler::r3::Identifiers;

use super::base::TcbOp;
use super::codegen::{Comments, TcbExpr, TcbIdentifier, push_span};
use super::context::Context;
use super::scope::Scope;
use crate::expression::{ExpressionResolver, bare_empty_array, push_tcb_expr};

/// The module of the types that a block uses.
pub(crate) const ANGULAR_CORE: &str = "@angular/core";

/// The parameter of an event handler.
pub(crate) const EVENT_PARAMETER: &str = "$event";

/// Process an `AST` expression and convert it into a `ts.Expression`, generating references to the
/// correct identifiers in the current scope.
pub(crate) fn tcb_expression<'t, 'a>(
    ast: &'t AngularExpression<'a>,
    tcb: &mut Context<'_, 't, 'a>,
    scope: Scope,
) -> TcbExpr {
    let mut source = String::with_capacity(64);
    let comments = push_tcb_expression(ast, &mut source, tcb, scope);
    TcbExpr::with_comments(source, comments)
}

/// Appends the text of [`tcb_expression`] to `out`, and returns its comments.
pub(crate) fn push_tcb_expression<'t, 'a>(
    ast: &'t AngularExpression<'a>,
    out: &mut String,
    tcb: &mut Context<'_, 't, 'a>,
    scope: Scope,
) -> Comments {
    TcbExpressionTranslator::new(tcb, scope, ExpressionPlace::Binding).translate(ast, out)
}

/// Wraps an expression in an `unwrapSignal` call which extracts the signal's value.
pub(crate) fn unwrap_writable_signal(
    expression: &TcbExpr,
    tcb: &mut Context<'_, '_, '_>,
) -> TcbExpr {
    let unwrap =
        tcb.env.reference_external_symbol(ANGULAR_CORE, Identifiers::UNWRAP_WRITABLE_SIGNAL);
    let mut source = unwrap.into_string();
    source.push('(');
    expression.print_to(&mut source);
    source.push(')');
    TcbExpr::new(source)
}

/// A `TcbOp` which renders an Angular expression (e.g. `{{foo() && bar.baz}}`).
///
/// Executing this operation returns nothing.
pub(crate) struct TcbExpressionOp<'t, 'a> {
    pub(crate) expression: &'t AngularExpression<'a>,
}

impl<'t, 'a> TcbOp<'t, 'a> for TcbExpressionOp<'t, 'a> {
    const OPTIONAL: bool = false;

    fn execute(self, tcb: &mut Context<'_, 't, 'a>, scope: Scope) -> Option<TcbIdentifier> {
        let expression = tcb_expression(self.expression, tcb, scope);
        scope.add_statement(tcb, expression);
        None
    }
}

/// A `TcbOp` which renders an Angular expression inside a conditional context.
/// This is used for `@defer` triggers (`when`, `prefetch when`, `hydrate when`)
/// to enable TypeScript's TS2774 diagnostic for uninvoked functions/signals.
///
/// Executing this operation returns nothing.
pub(crate) struct TcbConditionOp<'t, 'a> {
    pub(crate) expression: &'t AngularExpression<'a>,
}

impl<'t, 'a> TcbOp<'t, 'a> for TcbConditionOp<'t, 'a> {
    const OPTIONAL: bool = false;

    fn execute(self, tcb: &mut Context<'_, 't, 'a>, scope: Scope) -> Option<TcbIdentifier> {
        if !tcb.config.changes.has(Change::ConditionsOfDeferTriggers) {
            return TcbExpressionOp { expression: self.expression }.execute(tcb, scope);
        }
        // Wrap in an if-statement to enable TS2774 for uninvoked signals/functions.
        let mut source = String::from("if (");
        push_tcb_expression(self.expression, &mut source, tcb, scope).push_to(&mut source);
        source.push_str(") {}");
        scope.add_statement(tcb, TcbExpr::new(source));
        None
    }
}

/// Where an expression is. Upstream has a subclass of `TcbExpressionTranslator` for each place but
/// the first.
#[derive(Clone, Copy)]
pub(crate) enum ExpressionPlace<'t, 'a> {
    /// The value of a binding, and all others.
    Binding,
    /// The handler of an event (`TcbEventHandlerTranslator`).
    EventHandler,
    /// The tracking expression of a loop (`TcbForLoopTrackTranslator`).
    ForLoopTrack(&'t R3ForLoopBlock<'a>),
}

/// Translates the expressions of a scope.
pub(crate) struct TcbExpressionTranslator<'r, 'c, 't, 'a> {
    tcb: &'r mut Context<'c, 't, 'a>,
    scope: Scope,
    place: ExpressionPlace<'t, 'a>,
}

impl<'r, 'c, 't, 'a> TcbExpressionTranslator<'r, 'c, 't, 'a> {
    pub(crate) fn new(
        tcb: &'r mut Context<'c, 't, 'a>,
        scope: Scope,
        place: ExpressionPlace<'t, 'a>,
    ) -> Self {
        Self { tcb, scope, place }
    }

    pub(crate) fn translate(
        &mut self,
        ast: &'t AngularExpression<'a>,
        out: &mut String,
    ) -> Comments {
        // `push_tcb_expr` actually does the conversion. This is passed as a special resolver which
        // interprets specific expression nodes that interact with the `ImplicitReceiver`. These
        // nodes actually refer to identifiers within the current scope.
        let (config, offsets) = (self.tcb.config, self.tcb.offsets);
        push_tcb_expr(ast, out, self, &config, offsets)
    }

    fn print(&mut self, ast: &'t AngularExpression<'a>, out: &mut String) {
        self.translate(ast, out).push_to(out);
    }

    fn span(&self, span: AbsoluteSourceSpan) -> Comments {
        Comments::of_span(self.tcb.offsets.absolute_span(span))
    }

    /// Resolves a read of the implicit receiver.
    fn resolve_property_read(
        &mut self,
        ast: &'t AngularExpression<'a>,
        read: &'t PropertyRead<'a>,
        out: &mut String,
    ) -> Option<Comments> {
        // Recognize a property read on the implicit receiver corresponding with the event parameter
        // that is available in event bindings. Since this variable is a parameter of the handler
        // function that the converted expression becomes a child of, just create a reference to the
        // parameter by its name.
        if matches!(self.place, ExpressionPlace::EventHandler) && read.name == EVENT_PARAMETER {
            out.push_str(EVENT_PARAMETER);
            return Some(self.span(read.name_span));
        }

        // Try to resolve a bound target for this expression. If no such target is available, then
        // the expression is referencing the top-level component context. In that case, `None` is
        // returned here to let it fall through resolution so it will be caught when the
        // `ImplicitReceiver` is resolved.
        let target = self.tcb.bound_target.get_expression_target(ast)?;
        let declared_variable = self.scope.push_entity(self.tcb, target, out);
        let comments = Comments { declared_variable, ..self.span(read.source_span) };
        if let TemplateEntity::LetDeclaration(target) = target
            && !self.is_valid_let_declaration_access(target, read)
        {
            self.tcb.oob_recorder.let_used_before_definition(self.tcb.id, read, target);
            // Cast the expression to `any` so we don't produce additional diagnostics.
            // We don't use `mark_ignore_diagnostics` here, because it won't prevent duplicate
            // diagnostics for nested accesses in cases like `@let value = value.foo.bar.baz`.
            comments.push_to(out);
            out.push_str(" as any");
            return Some(Comments::NONE);
        }
        Some(comments)
    }

    /// Resolves a write to a template entity, through an assignment to `target` or an update.
    /// `push_write` completes the operation around the variable.
    fn resolve_write(
        &mut self,
        target: &'t AngularExpression<'a>,
        operation: AbsoluteSourceSpan,
        out: &mut String,
        start: &str,
        push_end: impl FnOnce(&mut Self, &mut String),
    ) -> Option<Comments> {
        let target = target.unwrap_write_target();
        let AngularExpression::PropertyRead(read) = target else { return None };
        if !is_context(&read.receiver) {
            return None;
        }
        let entity = self.tcb.bound_target.get_expression_target(target)?;

        out.push('(');
        out.push_str(start);
        self.scope.push_entity(self.tcb, entity, out);
        let is_binary = self.tcb.config.changes.has(Change::AssignmentsAsBinary);
        let mut comments = self.span(if is_binary { read.source_span } else { operation });
        comments.push_to(out);
        push_end(self, out);
        out.push(')');

        // Ignore diagnostics from TS produced for writes to `@let` and re-report them using our own
        // infrastructure. We can't rely on the TS reporting, because it includes the name of the
        // auto-generated TCB variable name.
        if let TemplateEntity::LetDeclaration(declaration) = entity {
            comments.ignores_diagnostics = true;
            self.tcb.oob_recorder.illegal_write_to_let_declaration(
                self.tcb.id,
                read,
                operation,
                declaration,
            );
        }
        Some(comments)
    }

    fn resolve_pipe(&mut self, ast: &'t BindingPipe<'a>, out: &mut String) -> Comments {
        // Upstream translates the expression before the pipe.
        let start = out.len();
        self.print(&ast.exp, out);
        let expression = out.split_off(start);

        if !self.tcb.config.check_type_of_pipes {
            out.push('(');
        }
        match self.pipe_inst(ast) {
            Some(pipe) => pipe.print_to(out),
            // Use an 'any' value to at least allow the rest of the expression to be checked.
            None => out.push_str("(0 as any)"),
        }
        out.push_str(".transform");
        push_span(out, self.tcb.offsets.absolute_span(ast.name_span));
        if !self.tcb.config.check_type_of_pipes {
            out.push_str(" as any)");
        }
        out.push('(');
        out.push_str(&expression);
        for arg in &ast.args {
            out.push_str(", ");
            self.print(arg, out);
        }
        out.push(')');
        self.span(ast.source_span)
    }

    /// The variable declared as the pipe's type. `None` if the pipe cannot be used, which is
    /// reported.
    fn pipe_inst(&mut self, ast: &'t BindingPipe<'a>) -> Option<TcbExpr> {
        let tcb = &mut *self.tcb;
        let Some(pipe) = tcb.get_pipe_by_name(&ast.name) else {
            // No pipe by that name exists in scope. Record this as an error.
            tcb.oob_recorder.missing_pipe(tcb.id, ast, tcb.offsets, tcb.host_is_standalone);
            return None;
        };
        if pipe.is_explicitly_deferred {
            let enclosing_blocks = tcb.bound_target.get_defer_blocks_of_pipe(ast);
            let (current_block_name, declared_blocks) = match enclosing_blocks.last() {
                None => (None, None),
                // Before blocks had imports of their own, one use outside of them made all uses
                // of the pipe wrong.
                Some(_) if !tcb.config.changes.has(Change::DeferredImportsByBlock) => {
                    if !tcb.bound_target.get_eagerly_used_pipes().contains(&ast.name.as_str()) {
                        return Some(tcb.env.pipe_inst(pipe));
                    }
                    (None, None)
                }
                Some(innermost) => {
                    let blocks = pipe.deferred_blocks.as_deref();
                    let mut names =
                        enclosing_blocks.iter().filter_map(|block| block.defined_name.as_deref());
                    if blocks.is_none_or(|blocks| names.any(|name| blocks.contains(&name))) {
                        return Some(tcb.env.pipe_inst(pipe));
                    }
                    (Some(innermost.defined_name.as_deref().unwrap_or("unnamed")), blocks)
                }
            };
            tcb.oob_recorder.deferred_pipe_used_eagerly(
                tcb.id,
                ast,
                tcb.offsets,
                current_block_name,
                declared_blocks,
            );
            return None;
        }
        Some(tcb.env.pipe_inst(pipe))
    }

    /// Resolves a call of a method: `receiver.name(args)` or `receiver?.name(args)`, with `?.`
    /// before the arguments or without.
    fn resolve_call(
        &mut self,
        ast: &'t AngularExpression<'a>,
        receiver: &'t AngularExpression<'a>,
        args: &'t [AngularExpression<'a>],
        out: &mut String,
    ) -> Option<Comments> {
        let (object, name) = match receiver {
            AngularExpression::PropertyRead(read) => (&read.receiver, &read.name),
            AngularExpression::SafePropertyRead(read) => (&read.receiver, &read.name),
            _ => return None,
        };

        if let [arg] = args
            && matches!(object, AngularExpression::ImplicitReceiver(_))
        {
            let end = match name.as_str() {
                // Resolve the special `$safeNavigationMigration(expr)` syntax to evaluate as the
                // wrapped expression.
                // `$safeNavigationMigration(expr)` -> `expr`
                // In the TCB this magic function will not affect the emitted TS
                // as Safe navigation expressions already returned `undefined` instead of null
                // see bug https://github.com/angular/angular/issues/37622
                "$safeNavigationMigration" => Some(")"),
                // Resolve the special `$any(expr)` syntax to insert a cast of the argument to type
                // `any`.
                // `$any(expr)` -> `expr as any`
                "$any" => Some(" as any)"),
                _ => None,
            };
            if let Some(end) = end {
                out.push('(');
                self.print(arg, out);
                out.push_str(end);
                return Some(self.span(ast.source_span()));
            }
        }

        // Upstream goes on to look for a bound target of the call. The binder only maps property
        // reads, so there is none: the receiver is resolved as one.
        None
    }

    fn is_valid_let_declaration_access(
        &self,
        target: &'t R3LetDeclaration<'a>,
        ast: &PropertyRead<'_>,
    ) -> bool {
        // Event listeners are allowed to read `@let` declarations before they're declared since the
        // callback won't be executed immediately.
        if matches!(self.place, ExpressionPlace::EventHandler) {
            return true;
        }
        let target_span = self.tcb.offsets.span(target.source_span);
        let ast_start = self.tcb.offsets.absolute_span(ast.source_span).start;

        // We only flag local references that occur before the declaration, because embedded views
        // are updated before the child views. In practice this means that something like
        // `<ng-template [ngIf]="true">{{value}}</ng-template> @let value = 1;` is valid.
        (target_span.start < ast_start && ast_start > target_span.end)
            || !self.scope.is_local(self.tcb, target)
    }

    /// Reports a variable that the tracking expression of a loop reads and may not.
    fn check_for_loop_track_access(
        &mut self,
        block: &'t R3ForLoopBlock<'a>,
        ast: &'t AngularExpression<'a>,
        read: &PropertyRead<'_>,
    ) {
        let Some(target) = self.tcb.bound_target.get_expression_target(ast) else { return };
        // Tracking expressions are only allowed to read the `$index`, the item and properties off
        // the component instance.
        let mut allowed = block
            .context_variables
            .iter()
            .filter(|variable| variable.value == "$index")
            .chain([&block.item]);
        if !allowed.any(|variable| target == TemplateEntity::Variable(variable)) {
            self.tcb.oob_recorder.illegal_for_loop_track_access(self.tcb.id, block, read);
        }
    }
}

/// Whether an expression is the component context.
fn is_context(ast: &AngularExpression<'_>) -> bool {
    matches!(ast, AngularExpression::ImplicitReceiver(_) | AngularExpression::ThisReceiver(_))
}

impl<'t, 'a> ExpressionResolver<'t, 'a> for TcbExpressionTranslator<'_, '_, 't, 'a> {
    /// Resolve an `AST` expression within the given scope.
    ///
    /// Some `AST` expressions refer to top-level concepts (references, variables, the component
    /// context). This method assists in resolving those.
    fn resolve(&mut self, ast: &'t AngularExpression<'a>, out: &mut String) -> Option<Comments> {
        match ast {
            AngularExpression::PropertyRead(read) if is_context(&read.receiver) => {
                if let ExpressionPlace::ForLoopTrack(block) = self.place {
                    self.check_for_loop_track_access(block, ast, read);
                }
                if matches!(read.receiver, AngularExpression::ThisReceiver(_)) {
                    return None;
                }
                self.resolve_property_read(ast, read, out)
            }
            AngularExpression::Binary(binary) if binary.operation.is_assignment() => self
                .resolve_write(&binary.left, binary.source_span, out, "", |this, out| {
                    out.push_str(" = ");
                    let value = bare_empty_array(&binary.right, &this.tcb.config);
                    this.print(value.unwrap_or(&binary.right), out);
                }),
            AngularExpression::Unary(unary) if unary.operator.is_update() => {
                let operator = unary.operator.as_str();
                let (start, end) = if unary.is_prefix { (operator, "") } else { ("", operator) };
                self.resolve_write(&unary.expr, unary.source_span, out, start, |_, out| {
                    out.push_str(end);
                })
            }
            // AST instances representing variables and references look very similar to property
            // reads or method calls from the component context: both have the shape
            // PropertyRead(ImplicitReceiver, 'propName') or Call(ImplicitReceiver, 'methodName').
            //
            // `translate` will first try to `resolve` the outer PropertyRead/Call. If this works,
            // it's because the `BoundTarget` found an expression target for the whole expression,
            // and therefore `translate` will never attempt to `resolve` the ImplicitReceiver of
            // that PropertyRead/Call.
            //
            // Therefore if `resolve` is called on an `ImplicitReceiver`, it's because no outer
            // PropertyRead/Call resolved to a variable or reference, and therefore this is a
            // property read or method call on the component context itself.
            AngularExpression::ImplicitReceiver(_) | AngularExpression::ThisReceiver(_) => {
                out.push_str("this");
                Some(Comments::NONE)
            }
            AngularExpression::BindingPipe(pipe) => Some(self.resolve_pipe(pipe, out)),
            AngularExpression::Call(call) => {
                self.resolve_call(ast, &call.receiver, &call.args, out)
            }
            AngularExpression::SafeCall(call) => {
                self.resolve_call(ast, &call.receiver, &call.args, out)
            }
            // This AST isn't special after all.
            _ => None,
        }
    }

    fn wrapped(&mut self, comments: Comments) {
        self.tcb.wrapped(comments);
    }
}
