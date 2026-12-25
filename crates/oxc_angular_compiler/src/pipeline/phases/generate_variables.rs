//! Generate variables phase.
//!
//! Generates semantic variable declarations for views that need them.
//!
//! This phase creates:
//! - Context variables for embedded views that need access to parent context
//! - Alias variables for @for loop context ($index, $first, etc.)
//! - Context read variables for @for loop context ($implicit, $index, $count, etc.)
//! - Context variable extractions inside listener handlers (from restored view)
//! - ContextLetReferenceExpr for @let declarations accessed from nested views
//!
//! Note: SavedView variables are created by the `save_restore_view` phase, not here.
//!
//! Angular generates a variable for every name in scope, and the variable
//! optimization drops the unused ones. A template can have many views and listeners
//! that see many names, so here a list of ops only gets a variable for the names it reads.
//!
//! Ported from Angular's `template/pipeline/src/phases/generate_variables.ts`.

use std::cell::RefCell;

use oxc_allocator::Box;
use oxc_str::Ident;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::ast::expression::AngularExpression;
use crate::ir::enums::{SemanticVariableKind, VariableFlags};
use crate::ir::expression::{
    BoundaryStateExpr, ContextExpr, ContextLetReferenceExpr, GetBoundaryExpr, IrExpression,
    NextContextExpr, ReferenceExpr, ResolvedPropertyReadExpr, SlotHandle, VisitorContextFlag,
    transform_expressions_in_create_op, transform_expressions_in_expression,
    transform_expressions_in_update_op,
};
use crate::ir::ops::{CreateOp, SlotId, UpdateOp, UpdateVariableOp, XrefId};
use crate::pipeline::compilation::{ComponentCompilationJob, ViewCompilationUnit};
use crate::pipeline::expression_store::ExpressionStore;

/// Information about a local reference collected from an element in a view.
#[derive(Debug, Clone)]
struct LocalRefInfo<'a> {
    /// Name of the local reference (e.g., "myDiv" from #myDiv).
    name: Ident<'a>,
    /// XrefId of the element this reference points to.
    target_id: XrefId,
    /// Slot of the target element.
    target_slot: Option<SlotId>,
    /// Offset of this reference among all refs on the element.
    offset: i32,
}

/// Information about a @let declaration collected from a view.
/// Corresponds to Angular's `LetDeclaration` interface.
#[derive(Debug, Clone)]
struct LetDeclarationInfo<'a> {
    /// XrefId of the @let declaration.
    target_id: XrefId,
    /// Slot of the @let declaration.
    target_slot: Option<SlotId>,
    /// Variable name.
    variable_name: Ident<'a>,
}

/// Lexical scope of a view, including a reference to its parent view's scope.
/// Corresponds to Angular's `Scope` interface.
#[derive(Debug)]
struct Scope<'a, 'b> {
    /// XrefId of the view this scope belongs to.
    view: XrefId,
    /// Context variables (name, value) from the view.
    context_variables: Vec<(Ident<'a>, Ident<'a>)>,
    /// Alias variables (name, expression) from the view, with the names each reads.
    alias_variables: Vec<(Ident<'a>, IrExpression<'a>, FxHashSet<Ident<'a>>)>,
    /// Local references collected from elements within the view.
    references: Vec<LocalRefInfo<'a>>,
    /// @let declarations collected from the view.
    let_declarations: Vec<LetDeclarationInfo<'a>>,
    /// `@boundary` blocks declared in the view (their `BoundaryCreateOp` xrefs).
    boundary_variables: Vec<XrefId>,
    /// The first variable of each name, by its place in the order they are generated in:
    /// that of the fields above, with the boundary variables after the aliases.
    names: FxHashMap<Ident<'a>, usize>,
    /// Parent scope, if any.
    parent: Option<&'b Scope<'a, 'b>>,
}

impl<'a, 'b> Scope<'a, 'b> {
    /// How many variables come before those of the `@let` declarations.
    fn first_let(&self) -> usize {
        self.context_variables.len()
            + self.alias_variables.len()
            + self.boundary_variables.len()
            + self.references.len()
    }

    /// How many variables a view, or a callback in it (`is_callback`), has of this scope.
    /// A view reads its own `@let` declarations without one.
    fn variable_count(&self, view_xref: XrefId, is_callback: bool) -> usize {
        let has_lets = self.view != view_xref || is_callback;
        self.first_let() + if has_lets { self.let_declarations.len() } else { 0 }
    }

    /// Whether an expression in this scope can read a variable by its name.
    fn has_names(&self) -> bool {
        self.ancestors().any(|scope| !scope.names.is_empty())
    }

    /// The scope and those around it, from the inside out.
    fn ancestors(&self) -> impl Iterator<Item = &Scope<'a, 'b>> {
        std::iter::successors(Some(self), |scope| scope.parent)
    }
}

/// Collects the names read in expressions, which resolve_names looks up in the scope.
struct NameReads<'e, 'a> {
    expressions: &'e ExpressionStore<'a>,
    names: RefCell<FxHashSet<Ident<'a>>>,
}

impl<'e, 'a> NameReads<'e, 'a> {
    fn new(expressions: &'e ExpressionStore<'a>) -> Self {
        Self { expressions, names: RefCell::default() }
    }

    fn visit(&self, expr: &IrExpression<'a>) {
        match expr {
            IrExpression::LexicalRead(read) => {
                self.names.borrow_mut().insert(read.name);
            }
            IrExpression::Ast(expr) => self.visit_angular_expression(expr),
            IrExpression::ExpressionRef(id) => {
                self.visit_angular_expression(self.expressions.get(*id));
            }
            _ => {}
        }
    }

    /// Any property may be the name of a variable: a few more don't matter.
    fn visit_angular_expression(&self, expr: &AngularExpression<'a>) {
        if let AngularExpression::PropertyRead(read) = expr {
            self.names.borrow_mut().insert(read.name);
        }
        expr.for_each_child(|child| self.visit_angular_expression(child));
    }

    // The visitors that resolve_names uses, which may change an expression, see all it reads.

    fn visit_create_op(&self, op: &mut CreateOp<'a>) {
        let visit = |expr: &mut IrExpression<'a>, _: VisitorContextFlag| self.visit(expr);
        transform_expressions_in_create_op(op, &visit, VisitorContextFlag::NONE);
    }

    fn visit_update_ops<'o>(&self, ops: impl Iterator<Item = &'o mut UpdateOp<'a>>)
    where
        'a: 'o,
    {
        let visit = |expr: &mut IrExpression<'a>, _: VisitorContextFlag| self.visit(expr);
        for op in ops {
            transform_expressions_in_update_op(op, &visit, VisitorContextFlag::NONE);
        }
    }

    fn visit_expression(&self, expr: &mut IrExpression<'a>) {
        let visit = |expr: &mut IrExpression<'a>, _: VisitorContextFlag| self.visit(expr);
        transform_expressions_in_expression(expr, &visit, VisitorContextFlag::NONE);
    }
}

/// Generates variable declarations for template contexts.
///
/// This phase analyzes each view's needs and creates Variable operations:
/// - Context variables when embedded views need parent component context
/// - Alias variables for computed @for expressions ($first, $last, $even, $odd)
/// - Context read variables for @for loop context ($implicit, $index, $count, etc.)
/// - ContextLetReferenceExpr for @let declarations accessed from nested views or callbacks
///
/// Following Angular's generate_variables.ts, this phase recursively processes views
/// with a scope chain, so nested views can access @let declarations from parent views.
pub fn generate_variables(job: &mut ComponentCompilationJob<'_>) {
    super::generate_arrow_functions::collect_arrow_functions(job);
    // Process views recursively starting from root, building scope chains
    recursively_process_view(job, job.root.xref, None);
}

/// Information about an operation that needs processing during view traversal.
/// This is a minimal representation collected in the first pass to guide the second pass.
enum ProcessAction {
    /// Recurse into a child view.
    RecurseChildView(XrefId),
    /// Generate variables for a listener's handler_ops.
    /// The usize is the index of the listener among all listeners in the view.
    GenerateListenerVars(usize),
    /// Process a repeater: recurse into child views, then generate trackByOps variables.
    ProcessRepeater {
        body_view: XrefId,
        empty_view: Option<XrefId>,
        has_track_by_ops: bool,
        repeater_xref: XrefId,
    },
}

/// Process a view and its child views recursively, building scope chains.
///
/// This corresponds to Angular's `recursivelyProcessView` function.
///
/// IMPORTANT: The order of processing within this function matches Angular's TypeScript
/// implementation exactly. Angular processes create ops in order, handling:
/// 1. Child view recursion immediately when encountering Template/Conditional/Repeater ops
/// 2. Listener variable generation immediately when encountering Listener ops
/// 3. Repeater track_by_ops variable generation immediately after processing repeater children
/// This order affects XrefId allocation and must be preserved for output compatibility.
fn recursively_process_view<'a, 'b>(
    job: &mut ComponentCompilationJob<'a>,
    view_xref: XrefId,
    parent_scope: Option<&'b Scope<'a, 'b>>,
) {
    // Build the scope for this view
    let scope = get_scope_for_view(job, view_xref, parent_scope);

    // First pass: collect minimal info about what actions to take.
    // This preserves iteration order while avoiding borrow conflicts.
    let actions = collect_process_actions(job, view_xref);

    // Second pass: process each action in order, matching Angular's exact sequence.
    // This is critical for XrefId allocation order.
    let mut listener_reads = listener_reads(job, view_xref, &scope);
    let mut listener_vars = Vec::with_capacity(listener_reads.len());
    for action in actions {
        match action {
            ProcessAction::RecurseChildView(child_xref) => {
                recursively_process_view(job, child_xref, Some(&scope));
            }
            ProcessAction::GenerateListenerVars(listener_index) => {
                let reads = std::mem::take(&mut listener_reads[listener_index]);
                // Generate variables for listener handler with is_callback=true
                listener_vars.push(generate_variables_in_scope_for_view(
                    job, view_xref, &scope, true, reads,
                ));
            }
            ProcessAction::ProcessRepeater {
                body_view,
                empty_view,
                has_track_by_ops,
                repeater_xref,
            } => {
                // Body view first - matches Angular generate_variables.ts lines 56-58
                // (NOT naming.ts which has a different order!)
                recursively_process_view(job, body_view, Some(&scope));
                // Then empty view (if present) - matches Angular generate_variables.ts lines 59-61
                if let Some(empty) = empty_view {
                    recursively_process_view(job, empty, Some(&scope));
                }
                // Then handle track_by_ops if present (matches Angular lines 62-64)
                // A name of an outer view (`track ref`) stays a read of the component. ngtsc of
                // 22.1.0-next.6 to 22.2 declares it in the create block of the view, and the track
                // function outside of that reads `ref_r1`: a ReferenceError, which is not copied.
                if has_track_by_ops {
                    let reads = track_by_reads(job, view_xref, repeater_xref);
                    let track_vars =
                        generate_variables_in_scope_for_view(job, view_xref, &scope, false, reads);
                    if !track_vars.is_empty() {
                        prepend_track_by_variables(job, view_xref, repeater_xref, track_vars);
                    }
                }
            }
        }
    }

    prepend_listener_variables(job, view_xref, listener_vars);

    // Generate variables for the view's update phase (matches Angular line 76)
    let reads = update_reads(job, view_xref, &scope);
    let variables = generate_variables_in_scope_for_view(job, view_xref, &scope, false, reads);
    prepend_variables_to_update(job, view_xref, variables);

    // Generate variables for arrow functions (matches Angular lines 78-82)
    // Arrow functions need variables with is_callback=true like listeners
    prepend_variables_to_arrow_functions(job, view_xref, &scope);
}

/// The view `view_xref`, and the job's stored expressions.
fn view_and_expressions<'j, 'a>(
    job: &'j mut ComponentCompilationJob<'a>,
    view_xref: XrefId,
) -> Option<(&'j mut ViewCompilationUnit<'a>, &'j ExpressionStore<'a>)> {
    let view = if view_xref == job.root.xref {
        &mut job.root
    } else {
        job.views.get_mut(&view_xref)?.as_mut()
    };
    Some((view, &job.expressions))
}

/// The names each listener of a view reads, in order.
fn listener_reads<'a>(
    job: &mut ComponentCompilationJob<'a>,
    view_xref: XrefId,
    scope: &Scope<'a, '_>,
) -> Vec<FxHashSet<Ident<'a>>> {
    let Some((view, expressions)) = view_and_expressions(job, view_xref) else {
        return Vec::new();
    };
    let has_names = scope.has_names();
    let mut all_reads = Vec::new();
    for op in view.create.iter_mut() {
        let (handler_ops, handler_expression) = match op {
            CreateOp::Listener(listener) => {
                (&mut listener.handler_ops, listener.handler_expression.as_mut())
            }
            CreateOp::TwoWayListener(listener) => (&mut listener.handler_ops, None),
            CreateOp::AnimationListener(listener) => (&mut listener.handler_ops, None),
            CreateOp::Animation(animation) => (&mut animation.handler_ops, None),
            _ => continue,
        };
        let reads = NameReads::new(expressions);
        if has_names {
            reads.visit_update_ops(handler_ops.iter_mut());
            if let Some(expr) = handler_expression {
                reads.visit_expression(expr);
            }
        }
        all_reads.push(reads.names.into_inner());
    }
    all_reads
}

/// The names the update ops of a view read. The `track` expressions of its `@for` blocks
/// see the variables of the update ops too (see `build_track_scope` in resolve_names).
fn update_reads<'a>(
    job: &mut ComponentCompilationJob<'a>,
    view_xref: XrefId,
    scope: &Scope<'a, '_>,
) -> FxHashSet<Ident<'a>> {
    if !scope.has_names() {
        return FxHashSet::default();
    }
    let Some((view, expressions)) = view_and_expressions(job, view_xref) else {
        return FxHashSet::default();
    };
    let reads = NameReads::new(expressions);
    reads.visit_update_ops(view.update.iter_mut());
    for op in view.create.iter_mut() {
        if matches!(op, CreateOp::RepeaterCreate(_)) {
            reads.visit_create_op(op);
        }
    }
    reads.names.into_inner()
}

/// The names the track_by_ops of a repeater read.
fn track_by_reads<'a>(
    job: &mut ComponentCompilationJob<'a>,
    view_xref: XrefId,
    repeater_xref: XrefId,
) -> FxHashSet<Ident<'a>> {
    let Some((view, expressions)) = view_and_expressions(job, view_xref) else {
        return FxHashSet::default();
    };
    let reads = NameReads::new(expressions);
    for op in view.create.iter_mut() {
        if let CreateOp::RepeaterCreate(repeater) = op
            && repeater.xref == repeater_xref
        {
            reads.visit_update_ops(repeater.track_by_ops.iter_mut().flatten());
        }
    }
    reads.names.into_inner()
}

/// Collect process actions from a view's create ops in iteration order.
/// This extracts the minimal information needed to guide the second pass
/// while preserving the exact iteration order from Angular's TypeScript implementation.
///
/// The key difference from the old collect_ops_info is that repeaters are ALWAYS
/// represented as ProcessRepeater (not split into separate child view actions),
/// ensuring the exact sequence: body recurse -> empty recurse -> trackByOps vars.
fn collect_process_actions(
    job: &ComponentCompilationJob<'_>,
    view_xref: XrefId,
) -> Vec<ProcessAction> {
    let is_root = view_xref == job.root.xref;
    let view =
        if is_root { Some(&job.root) } else { job.views.get(&view_xref).map(|v| v.as_ref()) };

    let Some(view) = view else {
        return Vec::new();
    };

    let mut actions = Vec::new();
    let mut listener_count = 0usize;

    for op in view.create.iter() {
        match op {
            // ConditionalCreate, ConditionalBranchCreate, Template: recurse into child view
            // (matches Angular lines 45-50)
            CreateOp::Conditional(cond) => {
                if job.views.contains_key(&cond.xref) || cond.xref == job.root.xref {
                    actions.push(ProcessAction::RecurseChildView(cond.xref));
                }
            }
            CreateOp::ConditionalBranch(branch) => {
                if job.views.contains_key(&branch.xref) || branch.xref == job.root.xref {
                    actions.push(ProcessAction::RecurseChildView(branch.xref));
                }
            }
            CreateOp::BoundaryErrorCreate(error) => {
                if job.views.contains_key(&error.xref) {
                    actions.push(ProcessAction::RecurseChildView(error.xref));
                }
            }
            CreateOp::Template(tmpl) => {
                if job.views.contains_key(&tmpl.embedded_view)
                    || tmpl.embedded_view == job.root.xref
                {
                    actions.push(ProcessAction::RecurseChildView(tmpl.embedded_view));
                }
            }
            // Projection with fallback: recurse into fallback view (matches Angular lines 51-55)
            CreateOp::Projection(proj) => {
                if let Some(fallback) = proj.fallback {
                    if job.views.contains_key(&fallback) || fallback == job.root.xref {
                        actions.push(ProcessAction::RecurseChildView(fallback));
                    }
                }
            }
            // RepeaterCreate: ALWAYS use ProcessRepeater to preserve exact sequence
            // (matches Angular lines 56-64)
            CreateOp::RepeaterCreate(repeater) => {
                let body_valid = job.views.contains_key(&repeater.body_view)
                    || repeater.body_view == job.root.xref;

                if body_valid {
                    let empty_valid = repeater
                        .empty_view
                        .map(|e| job.views.contains_key(&e) || e == job.root.xref)
                        .unwrap_or(false);

                    actions.push(ProcessAction::ProcessRepeater {
                        body_view: repeater.body_view,
                        empty_view: if empty_valid { repeater.empty_view } else { None },
                        has_track_by_ops: repeater.track_by_ops.is_some(),
                        repeater_xref: repeater.xref,
                    });
                }
            }
            // Listener, TwoWayListener, AnimationListener, Animation: generate handler variables
            // (matches Angular lines 66-72)
            CreateOp::Listener(_)
            | CreateOp::TwoWayListener(_)
            | CreateOp::AnimationListener(_)
            | CreateOp::Animation(_) => {
                actions.push(ProcessAction::GenerateListenerVars(listener_count));
                listener_count += 1;
            }
            _ => {}
        }
    }

    actions
}

/// Prepend the variables of each listener of a view, in order, to its handler_ops.
fn prepend_listener_variables<'a>(
    job: &mut ComponentCompilationJob<'a>,
    view_xref: XrefId,
    listener_vars: Vec<Vec<UpdateOp<'a>>>,
) {
    let allocator = job.allocator;
    let Some((view, _)) = view_and_expressions(job, view_xref) else { return };
    let mut listener_vars = listener_vars.into_iter();
    for op in view.create.iter_mut() {
        let handler_ops = match op {
            CreateOp::Listener(listener) => &mut listener.handler_ops,
            CreateOp::TwoWayListener(listener) => &mut listener.handler_ops,
            CreateOp::AnimationListener(listener) => &mut listener.handler_ops,
            CreateOp::Animation(animation) => &mut animation.handler_ops,
            _ => continue,
        };
        let Some(variables) = listener_vars.next() else { return };
        if !variables.is_empty() {
            prepend(allocator, handler_ops, variables);
        }
    }
}

/// Prepend variables to a repeater's track_by_ops (identified by xref).
fn prepend_track_by_variables<'a>(
    job: &mut ComponentCompilationJob<'a>,
    view_xref: XrefId,
    repeater_xref: XrefId,
    variables: Vec<UpdateOp<'a>>,
) {
    let is_root = view_xref == job.root.xref;
    let view = if is_root {
        &mut job.root
    } else if let Some(v) = job.views.get_mut(&view_xref) {
        v.as_mut()
    } else {
        return;
    };

    let allocator = job.allocator;

    // Find the repeater op by xref and prepend variables
    for op in view.create.iter_mut() {
        if let CreateOp::RepeaterCreate(repeater) = op {
            if repeater.xref == repeater_xref {
                if let Some(track_by_ops) = &mut repeater.track_by_ops {
                    prepend(allocator, track_by_ops, variables);
                }
                return; // Found and processed, we're done
            }
        }
    }
}

/// Build a scope for the given view.
///
/// This corresponds to Angular's `getScopeForView` function.
fn get_scope_for_view<'a, 'b>(
    job: &ComponentCompilationJob<'a>,
    view_xref: XrefId,
    parent: Option<&'b Scope<'a, 'b>>,
) -> Scope<'a, 'b> {
    let allocator = job.allocator;
    let is_root = view_xref == job.root.xref;
    let view =
        if is_root { Some(&job.root) } else { job.views.get(&view_xref).map(|v| v.as_ref()) };

    let (context_variables, alias_variables, references, let_declarations, boundary_variables) =
        if let Some(view) = view {
            // Collect context variables
            let ctx_vars: Vec<_> =
                view.context_variables.iter().map(|v| (v.name.clone(), v.value.clone())).collect();

            // Collect alias variables
            let alias = |name: Ident<'a>, mut expr: IrExpression<'a>| {
                let reads = NameReads::new(&job.expressions);
                reads.visit_expression(&mut expr);
                (name, expr, reads.names.into_inner())
            };
            let mut alias_vars: Vec<_> = view
                .aliases
                .iter()
                .map(|a| alias(a.identifier, a.expression.clone_in(allocator)))
                .collect();

            // Collect local references from create ops
            let refs = collect_local_refs_from_view(view);

            // Collect @let declarations from create ops
            let let_decls = collect_let_declarations_from_view(view);

            // Each @boundary gets a state variable. Each `$error` alias of an @error block
            // also becomes an alias of `bnd.error` in this (the parent) view, as Angular
            // adds it to `view.aliases` here.
            let mut boundaries = Vec::new();
            for op in view.create.iter() {
                match op {
                    CreateOp::BoundaryCreate(boundary) => boundaries.push(boundary.xref),
                    CreateOp::BoundaryErrorCreate(error) => {
                        for name in &error.error_variable_names {
                            let expr = boundary_error_expr(allocator, error.boundary_xref);
                            alias_vars.push(alias(*name, expr));
                        }
                    }
                    _ => {}
                }
            }

            (ctx_vars, alias_vars, refs, let_decls, boundaries)
        } else {
            (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new())
        };

    let mut names = FxHashMap::default();
    let variables = context_variables.iter().map(|(name, _)| Some(*name));
    let variables = variables
        .chain(alias_variables.iter().map(|(name, ..)| Some(*name)))
        .chain(boundary_variables.iter().map(|_| None))
        .chain(references.iter().map(|reference| Some(reference.name)))
        .chain(let_declarations.iter().map(|decl| Some(decl.variable_name)));
    for (index, name) in variables.enumerate() {
        if let Some(name) = name {
            names.entry(name).or_insert(index);
        }
    }

    Scope {
        view: view_xref,
        context_variables,
        alias_variables,
        references,
        let_declarations,
        boundary_variables,
        names,
        parent,
    }
}

/// Whether Angular gives the callbacks of a view a variable that needs the view restored: one
/// for a local reference or `@let` declaration of the view, even if the callback does not read it.
pub(super) fn declares_references(view: &ViewCompilationUnit<'_>) -> bool {
    view.create.iter().any(|op| match op {
        CreateOp::ElementStart(op) => !op.local_refs.is_empty(),
        CreateOp::Element(op) => !op.local_refs.is_empty(),
        CreateOp::Template(op) => !op.local_refs.is_empty(),
        CreateOp::Conditional(op) => !op.local_refs.is_empty(),
        CreateOp::ConditionalBranch(op) => !op.local_refs.is_empty(),
        CreateOp::DeclareLet(_) => true,
        _ => false,
    })
}

/// Collect local references from a view's create operations.
fn collect_local_refs_from_view<'a>(
    view: &crate::pipeline::compilation::ViewCompilationUnit<'a>,
) -> Vec<LocalRefInfo<'a>> {
    let mut refs = Vec::new();
    for op in view.create.iter() {
        match op {
            CreateOp::ElementStart(el) => {
                for (offset, local_ref) in el.local_refs.iter().enumerate() {
                    refs.push(LocalRefInfo {
                        name: local_ref.name.clone(),
                        target_id: el.xref,
                        target_slot: el.slot,
                        offset: offset as i32,
                    });
                }
            }
            CreateOp::Element(el) => {
                for (offset, local_ref) in el.local_refs.iter().enumerate() {
                    refs.push(LocalRefInfo {
                        name: local_ref.name.clone(),
                        target_id: el.xref,
                        target_slot: el.slot,
                        offset: offset as i32,
                    });
                }
            }
            CreateOp::Template(tmpl) => {
                for (offset, local_ref) in tmpl.local_refs.iter().enumerate() {
                    refs.push(LocalRefInfo {
                        name: local_ref.name.clone(),
                        target_id: tmpl.xref,
                        target_slot: tmpl.slot,
                        offset: offset as i32,
                    });
                }
            }
            CreateOp::Conditional(cond) => {
                for (offset, local_ref) in cond.local_refs.iter().enumerate() {
                    refs.push(LocalRefInfo {
                        name: local_ref.name.clone(),
                        target_id: cond.xref,
                        target_slot: cond.slot,
                        offset: offset as i32,
                    });
                }
            }
            CreateOp::ConditionalBranch(branch) => {
                for (offset, local_ref) in branch.local_refs.iter().enumerate() {
                    refs.push(LocalRefInfo {
                        name: local_ref.name.clone(),
                        target_id: branch.xref,
                        target_slot: branch.slot,
                        offset: offset as i32,
                    });
                }
            }
            _ => {}
        }
    }
    refs
}

/// Collect @let declarations from a view's create operations.
fn collect_let_declarations_from_view<'a>(
    view: &crate::pipeline::compilation::ViewCompilationUnit<'a>,
) -> Vec<LetDeclarationInfo<'a>> {
    let mut let_decls = Vec::new();
    for op in view.create.iter() {
        if let CreateOp::DeclareLet(decl) = op {
            let_decls.push(LetDeclarationInfo {
                target_id: decl.xref,
                target_slot: decl.slot,
                variable_name: decl.name.clone(),
            });
        }
    }
    let_decls
}

/// Generate variable ops for the variables in scope for a view that `reads` names, and for the
/// contexts and boundary states, which other phases look for.
///
/// This corresponds to Angular's `generateVariablesInScopeForView` function, which generates all
/// of them. Each still takes its xref.
fn generate_variables_in_scope_for_view<'a>(
    job: &mut ComponentCompilationJob<'a>,
    view_xref: XrefId,
    scope: &Scope<'a, '_>,
    is_callback: bool,
    reads: FxHashSet<Ident<'a>>,
) -> Vec<UpdateOp<'a>> {
    let mut read_variables = find_variables(view_xref, scope, is_callback, reads);
    read_variables.sort_unstable();
    // One op has to stand for the unused variables (see `UpdateVariableOp::unused`).
    if read_variables.is_empty()
        && scope.parent.is_none()
        && scope.boundary_variables.is_empty()
        && scope.variable_count(view_xref, is_callback) > 0
    {
        read_variables.push((0, 0));
    }
    let mut read_variables = read_variables.into_iter().peekable();

    let allocator = job.allocator;
    let mut new_ops = Vec::new();
    let mut angular_count = 0;
    for (depth, scope) in scope.ancestors().enumerate() {
        // If scope.view !== view.xref, we need a NextContext to navigate to parent
        if scope.view != view_xref {
            let xref = job.allocate_xref_id();
            new_ops.push(create_next_context_variable(allocator, xref, scope.view));
            angular_count += 1;
        }

        // Per Angular's generate_variables.ts lines 293-304:
        // If scope.view !== view.xref (cross-view) OR is_callback (listener handler),
        // create ContextLetReferenceExpr for @let declarations
        let count = scope.variable_count(view_xref, is_callback && depth == 0);
        angular_count += count;
        let first_xref = job.allocate_xref_ids(count);
        let xref = |index: usize| XrefId::new(first_xref.0 + index as u32);

        let first_alias = scope.context_variables.len();
        let first_boundary = first_alias + scope.alias_variables.len();
        let first_reference = first_boundary + scope.boundary_variables.len();
        let mut boundaries = scope.boundary_variables.iter().zip(first_boundary..).peekable();
        loop {
            let read = read_variables.next_if(|&(at, index)| {
                at == depth && boundaries.peek().is_none_or(|(_, boundary)| index < *boundary)
            });
            let Some((_, index)) = read else {
                // Add the next boundary state variable
                let Some((&boundary, index)) = boundaries.next() else { break };
                let xref = xref(index);
                new_ops.push(create_boundary_state_variable(allocator, xref, scope.view, boundary));
                continue;
            };
            let xref = xref(index);
            new_ops.push(if let Some((name, value)) = scope.context_variables.get(index) {
                create_context_read_variable(allocator, xref, scope.view, *name, *value)
            } else if index < first_boundary {
                let (name, expr, _) = &scope.alias_variables[index - first_alias];
                let expr = expr.clone_in(allocator);
                create_alias_variable(allocator, xref, scope.view, *name, expr)
            } else if index < scope.first_let() {
                let reference = &scope.references[index - first_reference];
                create_reference_variable(allocator, xref, scope.view, reference.clone())
            } else {
                let decl = &scope.let_declarations[index - scope.first_let()];
                create_context_let_reference_variable(
                    allocator,
                    xref,
                    scope.view,
                    decl.variable_name,
                    decl.target_id,
                    decl.target_slot,
                )
            });
        }
    }
    let unused = angular_count - new_ops.len();
    if let Some(UpdateOp::Variable(variable)) = new_ops.last_mut() {
        variable.unused = unused as u32;
    }
    new_ops
}

/// The variables in scope that `reads` and the aliases among them name: how many scopes out each
/// one is, and its place there. The innermost variable of a name hides the others.
fn find_variables<'a>(
    view_xref: XrefId,
    scope: &Scope<'a, '_>,
    is_callback: bool,
    mut reads: FxHashSet<Ident<'a>>,
) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut names: Vec<_> = reads.iter().copied().collect();
    while let Some(name) = names.pop() {
        let variable = scope.ancestors().enumerate().find_map(|(depth, scope)| {
            let index = *scope.names.get(&name)?;
            let count = scope.variable_count(view_xref, is_callback && depth == 0);
            (index < count).then_some((scope, depth, index))
        });
        let Some((scope, depth, index)) = variable else { continue };
        found.push((depth, index));
        let alias = index.checked_sub(scope.context_variables.len());
        if let Some((.., alias_reads)) = alias.and_then(|index| scope.alias_variables.get(index)) {
            names.extend(alias_reads.iter().copied().filter(|name| reads.insert(*name)));
        }
    }
    found
}

/// Puts `variables` before `ops`.
fn prepend<'a>(
    allocator: &'a oxc_allocator::Allocator,
    ops: &mut oxc_allocator::Vec<'a, UpdateOp<'a>>,
    variables: Vec<UpdateOp<'a>>,
) {
    let mut all = oxc_allocator::Vec::with_capacity_in(variables.len() + ops.len(), &allocator);
    all.extend(variables);
    all.append(ops);
    *ops = all;
}

/// Prepend variables to a view's update phase.
fn prepend_variables_to_update<'a>(
    job: &mut ComponentCompilationJob<'a>,
    view_xref: XrefId,
    variables: Vec<UpdateOp<'a>>,
) {
    if variables.is_empty() {
        return;
    }

    let is_root = view_xref == job.root.xref;
    let view = if is_root {
        &mut job.root
    } else if let Some(v) = job.views.get_mut(&view_xref) {
        v.as_mut()
    } else {
        return;
    };

    // Insert in reverse order since we push_front
    for var in variables.into_iter().rev() {
        view.update.push_front(var);
    }
}

/// Prepend variables to arrow functions in a view.
/// This matches Angular's lines 78-82 in generate_variables.ts:
/// ```typescript
/// for (const expr of view.functions) {
///   expr.ops.prepend(
///     generateVariablesInScopeForView(view, getScopeForView(view, parentScope), true),
///   );
/// }
/// ```
fn prepend_variables_to_arrow_functions<'a>(
    job: &mut ComponentCompilationJob<'a>,
    view_xref: XrefId,
    scope: &Scope<'a, '_>,
) {
    let Some((view, expressions)) = view_and_expressions(job, view_xref) else { return };
    let functions: Vec<_> = view.functions.iter().copied().collect();
    let has_names = scope.has_names();
    let all_reads: Vec<_> = functions
        .iter()
        .map(|&func_ptr| {
            let reads = NameReads::new(expressions);
            if has_names {
                // SAFETY: These pointers are valid as they point to ArrowFunctionExpr
                // allocated in the allocator and stored in the view's functions vec.
                let func = unsafe { &mut *func_ptr };
                reads.visit_update_ops(func.ops.iter_mut());
                reads.visit_expression(&mut func.body);
            }
            reads.names.into_inner()
        })
        .collect();

    // Each arrow function gets its own variables, as a listener does.
    let allocator = job.allocator;
    for (func_ptr, reads) in functions.into_iter().zip(all_reads) {
        let variables = generate_variables_in_scope_for_view(job, view_xref, scope, true, reads);
        // SAFETY: As above.
        let func = unsafe { &mut *func_ptr };
        prepend(allocator, &mut func.ops, variables);
    }
}

/// Creates a NextContext variable for navigating to a parent view's context.
///
/// Per TypeScript's generate_variables.ts, the variable is created with `name: null`
/// so that the naming phase will assign it a proper unique name like `ctx_r0`.
fn create_next_context_variable<'a>(
    allocator: &'a oxc_allocator::Allocator,
    xref: XrefId,
    context_view: XrefId,
) -> UpdateOp<'a> {
    let initializer = IrExpression::NextContext(Box::new_in(
        NextContextExpr { steps: 1, source_span: None },
        &allocator,
    ));

    UpdateOp::Variable(UpdateVariableOp {
        base: Default::default(),
        xref,
        kind: SemanticVariableKind::Context,
        name: Ident::from(""), // Empty = naming phase will assign it
        initializer: Box::new_in(initializer, &allocator),
        flags: VariableFlags::NONE,
        view: Some(context_view),
        local: false,
        unused: 0,
    })
}

/// Creates a variable that reads a context variable (e.g., $index from @for loop).
///
/// Per Angular's generate_variables.ts (lines 253-268):
/// - Creates a `ContextExpr(scope.view)` as the receiver
/// - The `ContextExpr` is later resolved by `resolve_contexts` to either:
///   - `ctx` if it's the current view's context
///   - `ReadVariableExpr(var_xref)` if it's a parent view's context (accessed via nextContext)
/// - If value equals `CTX_REF`, use the context directly (no property access)
fn create_context_read_variable<'a>(
    allocator: &'a oxc_allocator::Allocator,
    xref: XrefId,
    view_xref: XrefId,
    name: Ident<'a>,
    context_value: Ident<'a>,
) -> UpdateOp<'a> {
    use crate::pipeline::compilation::CTX_REF;

    // Create a ContextExpr for the scope's view (not the current view!)
    // This will be resolved by resolve_contexts to either `ctx` or `ReadVariable(nextContext_var)`
    let context_expr = IrExpression::Context(Box::new_in(
        ContextExpr { view: view_xref, source_span: None },
        &allocator,
    ));

    // Per Angular's generate_variables.ts line 257-258:
    // "We either read the context, or, if the variable is CTX_REF, use the context directly."
    let initializer = if context_value.as_str() == CTX_REF {
        // Use the context directly (e.g., for conditional expression aliases like `@if (alias = expr)`)
        context_expr
    } else {
        // Create a property read from the context: ctx.$implicit, ctx.$index, etc.
        IrExpression::ResolvedPropertyRead(Box::new_in(
            ResolvedPropertyReadExpr {
                receiver: Box::new_in(context_expr, &allocator),
                name: context_value,
                optional: false,
                source_span: None,
            },
            &allocator,
        ))
    };

    UpdateOp::Variable(UpdateVariableOp {
        base: Default::default(),
        xref,
        kind: SemanticVariableKind::Identifier,
        name,
        initializer: Box::new_in(initializer, &allocator),
        flags: VariableFlags::NONE,
        view: Some(view_xref),
        local: false,
        unused: 0,
    })
}

/// Creates an alias variable for computed @for loop context values.
fn create_alias_variable<'a>(
    allocator: &'a oxc_allocator::Allocator,
    xref: XrefId,
    view_xref: XrefId,
    name: Ident<'a>,
    expression: IrExpression<'a>,
) -> UpdateOp<'a> {
    UpdateOp::Variable(UpdateVariableOp {
        base: Default::default(),
        xref,
        kind: SemanticVariableKind::Alias,
        name,
        initializer: Box::new_in(expression, &allocator),
        flags: VariableFlags::ALWAYS_INLINE,
        view: Some(view_xref),
        local: false,
        unused: 0,
    })
}

/// `bnd.error` for the given boundary.
fn boundary_error_expr(allocator: &oxc_allocator::Allocator, boundary: XrefId) -> IrExpression<'_> {
    let state = IrExpression::BoundaryState(Box::new_in(
        BoundaryStateExpr { target: boundary, target_slot: SlotHandle::new() },
        &allocator,
    ));
    IrExpression::ResolvedPropertyRead(Box::new_in(
        ResolvedPropertyReadExpr {
            receiver: Box::new_in(state, &allocator),
            name: Ident::from("error"),
            optional: false,
            source_span: None,
        },
        &allocator,
    ))
}

/// Creates the variable holding a boundary's state (`const bnd_rN = ɵɵgetBoundary(slot)`).
fn create_boundary_state_variable(
    allocator: &oxc_allocator::Allocator,
    xref: XrefId,
    view_xref: XrefId,
    boundary: XrefId,
) -> UpdateOp<'_> {
    let initializer = IrExpression::GetBoundary(Box::new_in(
        GetBoundaryExpr { target: boundary, target_slot: SlotHandle::new() },
        &allocator,
    ));
    UpdateOp::Variable(UpdateVariableOp {
        base: Default::default(),
        xref,
        kind: SemanticVariableKind::BoundaryState,
        name: Ident::from(""),
        initializer: Box::new_in(initializer, &allocator),
        flags: VariableFlags::NONE,
        view: Some(view_xref),
        local: false,
        unused: 0,
    })
}

/// Creates a variable for a local reference (#myRef).
fn create_reference_variable<'a>(
    allocator: &'a oxc_allocator::Allocator,
    xref: XrefId,
    view_xref: XrefId,
    local_ref: LocalRefInfo<'a>,
) -> UpdateOp<'a> {
    let target_slot = match local_ref.target_slot {
        Some(slot) => SlotHandle::with_slot(slot),
        None => SlotHandle::new(),
    };

    let initializer = IrExpression::Reference(Box::new_in(
        ReferenceExpr {
            target: local_ref.target_id,
            target_slot,
            offset: local_ref.offset,
            source_span: None,
        },
        &allocator,
    ));

    UpdateOp::Variable(UpdateVariableOp {
        base: Default::default(),
        xref,
        kind: SemanticVariableKind::Identifier,
        name: local_ref.name,
        initializer: Box::new_in(initializer, &allocator),
        flags: VariableFlags::NONE,
        view: Some(view_xref),
        local: false,
        unused: 0,
    })
}

/// Creates a variable for a @let declaration accessed from a different view or callback.
///
/// This creates a ContextLetReferenceExpr which will be reified to ɵɵreadContextLet(slot).
fn create_context_let_reference_variable<'a>(
    allocator: &'a oxc_allocator::Allocator,
    xref: XrefId,
    view: XrefId,
    name: Ident<'a>,
    target_id: XrefId,
    target_slot: Option<SlotId>,
) -> UpdateOp<'a> {
    let slot_handle = match target_slot {
        Some(slot) => SlotHandle::with_slot(slot),
        None => SlotHandle::new(),
    };

    let initializer = IrExpression::ContextLetReference(Box::new_in(
        ContextLetReferenceExpr { target: target_id, target_slot: slot_handle, source_span: None },
        &allocator,
    ));

    UpdateOp::Variable(UpdateVariableOp {
        base: Default::default(),
        xref,
        kind: SemanticVariableKind::Identifier,
        name,
        initializer: Box::new_in(initializer, &allocator),
        flags: VariableFlags::NONE,
        view: Some(view),
        local: false,
        unused: 0,
    })
}
