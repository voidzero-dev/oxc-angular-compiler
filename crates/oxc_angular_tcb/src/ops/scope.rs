//! Ported from `@angular/compiler`, `src/typecheck/ops/scope.ts`.

use std::rc::Rc;

use oxc_angular_binder::changes::Change;
use oxc_angular_binder::directive_matching::{CssSelector, is_explicit_ng_template};
use oxc_angular_binder::nodes::NodeKey;
use oxc_angular_binder::t2_api::{DirectiveOwner, ElementTrigger, ScopedNode, TemplateEntity};
use oxc_angular_compiler::ast::r3::{
    R3BoundAttribute, R3BoundEvent, R3Component, R3DeferredBlock, R3DeferredBlockTriggers,
    R3Directive, R3Element, R3HostElement, R3Icu, R3IcuPlaceholder, R3LetDeclaration, R3Node,
    R3Reference, R3Template,
};
use oxc_angular_compiler::is_js_whitespace;
use oxc_angular_compiler::parser::html::split_ns_name;
use rustc_hash::FxHashMap;

use super::base::{AnyOp, QueuedOp};
use super::bindings::{Claimed, inputs_of, outputs_of};
use super::boundary::TcbBoundaryOp;
use super::codegen::{Guard, TcbExpr, TcbIdentifier, push_guards};
use super::completions::TcbComponentContextCompletionOp;
use super::content_projection::TcbControlFlowContentProjectionOp;
use super::context::{Context, TcbDirectives, TcbReferenceTarget};
use super::directive_constructor::TcbDirectiveCtorOp;
use super::directive_type::TcbDirectiveTypeOp;
use super::element::TcbElementOp;
use super::events::{TcbDirectiveOutputsOp, TcbUnclaimedOutputsOp};
use super::expression::{TcbConditionOp, TcbExpressionOp, tcb_expression};
use super::for_block::TcbForOfOp;
use super::host::TcbHostElementOp;
use super::if_block::TcbIfBlockOp;
use super::inputs::{TcbDirectiveInputsOp, TcbUnclaimedInputsOp};
use super::intersection_observer::TcbIntersectionObserverOp;
use super::r#let::TcbLetDeclarationOp;
use super::references::{TcbInvalidReferenceOp, TcbReferenceOp, TcbReferenceOpTarget};
use super::schema::{SchemaElement, TcbDomSchemaCheckerOp};
use super::selectorless::TcbComponentNodeOp;
use super::signal_forms::{
    CustomFormControlType, TcbNativeFieldOp, TcbNativeRadioButtonFieldOp,
    get_custom_field_directive_type, is_form_control, native_field,
};
use super::switch_block::TcbSwitchOp;
use super::template::{TcbTemplateBodyOp, TcbTemplateContextOp};
use super::variables::{TcbBlockImplicitVariableOp, TcbBlockVariableOp, TcbTemplateVariableOp};
use crate::api::{AddedTypeCtor, DiagnosticSeverity, TcbDirectiveMetadata};
use crate::expression::{Precedence, bare_empty_array};
use crate::oob::NamedDependencyNode;
use crate::type_check_block::DeclaredDirectives;

/// Local scope within the type check block for a particular template.
///
/// The top-level template and each nested `<ng-template>` have their own `Scope`, which exist in a
/// hierarchy. The structure of this hierarchy mirrors the syntactic scopes in the generated type
/// check block, where each nested template is encased in an `if` structure.
///
/// As a template's `TcbOp`s are executed in a given `Scope`, statements are added via
/// `add_statement`. When this processing is complete, the `Scope` can be turned into statements
/// via `render`.
///
/// If a `TcbOp` requires the output of another, it can call `resolve`.
///
/// This is the index of a [`ScopeData`] of the [`Context`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Scope(u32);

/// The position of an operation.
#[derive(Clone, Copy, Debug)]
pub(crate) struct OpIndex {
    scope: Scope,
    index: u32,
}

/// What a [`Scope`] has.
pub(crate) struct ScopeData<'t, 'a> {
    parent: Option<Scope>,
    /// The guard.
    guard: Option<Guard>,
    /// A queue of operations which need to be performed to generate the TCB code for this scope.
    ///
    /// This can contain either an operation which has yet to be executed, or the memoized result of
    /// executing the operation. As operations are executed, their results are written into the
    /// queue, overwriting the original operation.
    ///
    /// If an operation is in the process of being executed, it is temporarily overwritten here with
    /// [`TcbIdentifier::CircularFallback`]. This way, if a cycle is encountered where an operation
    /// depends transitively on its own result, the inner operation will infer the least narrow type
    /// that fits instead. This has the same semantics as TypeScript itself when types are
    /// referenced circularly.
    op_queue: Vec<QueuedOp<'t, 'a>>,
    /// A map of the names of `LetDeclaration`s to the index of their op in the queue.
    ///
    /// Assumes that there won't be duplicated `@let` declarations within the same scope.
    let_decl_op_map: FxHashMap<&'t str, (OpIndex, &'t R3LetDeclaration<'a>)>,
    /// The names of the variables of the scope, and then those of its references.
    local_names: Vec<&'t str>,
    /// Statements for this template.
    ///
    /// Executing the operations in the queue populates this array.
    statements: Vec<TcbExpr>,
}

impl Scope {
    fn data<'c, 't, 'a>(self, tcb: &'c mut Context<'_, 't, 'a>) -> &'c mut ScopeData<'t, 'a> {
        &mut tcb.scopes[self.0 as usize]
    }

    /// Constructs a `Scope` given either a `Template` or a list of `Node`s.
    ///
    /// * `parent_scope` - the `Scope` of the parent template (if any) or `None` if this is the root
    ///   `Scope`.
    /// * `scoped_node` - Node that provides the scope around the child nodes (e.g. a `Template`
    ///   node exposing variables to its children).
    /// * `children` - Child nodes that should be appended to the TCB.
    /// * `guard` - an expression that is applied to this scope for type narrowing purposes.
    pub(crate) fn for_nodes<'t, 'a>(
        tcb: &mut Context<'_, 't, 'a>,
        parent_scope: Option<Scope>,
        scoped_node: Option<ScopedNode<'t, 'a>>,
        children: &'t [R3Node<'a>],
        guard: Option<Guard>,
    ) -> Scope {
        let scope = Self(offset(tcb.scopes.len()));
        tcb.scopes.push(ScopeData {
            parent: parent_scope,
            guard,
            op_queue: Vec::new(),
            let_decl_op_map: FxHashMap::default(),
            local_names: Vec::new(),
            statements: Vec::new(),
        });

        if parent_scope.is_none() && tcb.config.enable_template_type_checker {
            // Add an autocompletion point for the component context.
            scope.push_op(tcb, TcbComponentContextCompletionOp);
        }

        match scoped_node {
            // If given an actual `Template` instance, then process any additional information it
            // has.
            Some(ScopedNode::Template(template)) => {
                // The template's variable declarations need to be added as `TcbVariableOp`s.
                for (index, variable) in template.variables.iter().enumerate() {
                    // Validate that variables on the `Template` are only declared once.
                    let mut declared = template.variables[..index].iter();
                    if let Some(first) = declared.find(|first| first.name == variable.name) {
                        tcb.oob_recorder.duplicate_template_var(tcb.id, variable, first);
                    }
                    let op = scope.push_op(tcb, TcbTemplateVariableOp { template, variable });
                    scope.register_variable(tcb, variable.into(), op);
                }
            }
            Some(ScopedNode::IfBlockBranch(branch)) => {
                if let (Some(expression), Some(variable)) =
                    (&branch.expression, &branch.expression_alias)
                {
                    let empty_array = bare_empty_array(expression, &tcb.config);
                    let initializer = tcb_expression(empty_array.unwrap_or(expression), tcb, scope);
                    let is_wrapped = empty_array.is_none();
                    let op = TcbBlockVariableOp { initializer, is_wrapped, variable };
                    let op = scope.push_op(tcb, op);
                    scope.register_variable(tcb, variable.into(), op);
                }
            }
            Some(ScopedNode::BoundaryErrorBlock(block)) => {
                for variable in &block.context_variables {
                    let initializer = match variable.value.as_str() {
                        "$error" => "(err as Error)",
                        "$reset" => "(() => {})",
                        // The parser makes no others.
                        _ => continue,
                    };
                    let initializer = TcbExpr::new(initializer);
                    let op = TcbBlockVariableOp { initializer, is_wrapped: true, variable };
                    let op = scope.push_op(tcb, op);
                    scope.register_variable(tcb, variable.into(), op);
                }
            }
            Some(ScopedNode::ForLoopBlock(block)) => {
                // Register the variable for the loop so it can be resolved by children. It'll be
                // declared once the loop is created.
                let loop_initializer = QueuedOp::Done(Some(tcb.allocate_id()));
                let op = scope.push_queued(tcb, loop_initializer);
                scope.register_variable(tcb, (&block.item).into(), op);

                for variable in &block.context_variables {
                    // The parser makes no variables with other values.
                    let Some(ty) = for_loop_context_variable_type(&variable.value) else {
                        continue;
                    };
                    let op = scope.push_op(tcb, TcbBlockImplicitVariableOp { ty, variable });
                    scope.register_variable(tcb, variable.into(), op);
                }
            }
            Some(ScopedNode::HostElement(element)) => scope.append_host_element(tcb, element),
            _ => {}
        }
        scope.append_nodes(tcb, children);

        // Once everything is registered, we need to check if there are `@let` declarations that
        // conflict with other local symbols defined after them.
        if !scope.data(tcb).let_decl_op_map.is_empty() {
            for name in std::mem::take(&mut scope.data(tcb).local_names) {
                if let Some(&(_, declaration)) = scope.data(tcb).let_decl_op_map.get(name) {
                    tcb.oob_recorder.conflicting_declaration(tcb.id, declaration);
                }
            }
        }
        scope
    }

    /// Registers a local variable or reference with the scope.
    fn register_variable<'t, 'a>(
        self,
        tcb: &mut Context<'_, 't, 'a>,
        variable: TemplateEntity<'t, 'a>,
        op: OpIndex,
    ) {
        tcb.node_ops.insert(variable.key(), op);
        self.data(tcb).local_names.push(variable.name());
    }

    fn push_queued<'t, 'a>(self, tcb: &mut Context<'_, 't, 'a>, op: QueuedOp<'t, 'a>) -> OpIndex {
        let queue = &mut self.data(tcb).op_queue;
        queue.push(op);
        OpIndex { scope: self, index: offset(queue.len() - 1) }
    }

    /// Appends an operation to the queue.
    fn push_op<'t, 'a>(
        self,
        tcb: &mut Context<'_, 't, 'a>,
        op: impl Into<AnyOp<'t, 'a>>,
    ) -> OpIndex {
        self.push_queued(tcb, QueuedOp::Pending(op.into()))
    }

    /// Look up the variable of a template variable, a `@let` declaration or a local ref, in the
    /// current `Scope` including any parent scope(s), and append it to `out`. The result is the
    /// [`Comments::declared_variable`](super::codegen::Comments) of the expression.
    ///
    /// Upstream has one method `resolve` for all kinds of nodes.
    pub(crate) fn push_entity<'t, 'a>(
        self,
        tcb: &mut Context<'_, 't, 'a>,
        entity: TemplateEntity<'t, 'a>,
        out: &mut String,
    ) -> Option<u32> {
        let op = match entity {
            TemplateEntity::LetDeclaration(node) => self.let_declaration_op(tcb, &node.name),
            TemplateEntity::Reference(_) | TemplateEntity::Variable(_) => {
                tcb.node_ops.get(&entity.key()).copied()
            }
        };
        let is_pending = op.is_some_and(|op| {
            let queue = &op.scope.data(tcb).op_queue;
            matches!(queue[op.index as usize], QueuedOp::Pending(_))
        });
        let variable = resolve_op(tcb, op);
        tcb.push_entity_variable(variable, out);
        match variable {
            TcbIdentifier::Variable(id) if is_pending => Some(id),
            _ => None,
        }
    }

    /// Look up what stands for a node: the DOM node of an element, or the context of a template.
    pub(crate) fn resolve_node<'t, 'a>(
        tcb: &mut Context<'_, 't, 'a>,
        node: DirectiveOwner<'t, 'a>,
    ) -> TcbIdentifier {
        let op = tcb.node_ops.get(&node.key()).copied();
        resolve_op(tcb, op)
    }

    /// Look up the instance of a directive on a node.
    pub(crate) fn resolve_directive<'t, 'a>(
        tcb: &mut Context<'_, 't, 'a>,
        node: DirectiveOwner<'t, 'a>,
        directive: &TcbDirectiveMetadata<'t>,
    ) -> TcbIdentifier {
        let op = tcb.directive_ops.get(&(node.key(), directive.id)).copied();
        resolve_op(tcb, op)
    }

    /// The directives of nodes that the block has a variable for.
    pub(crate) fn declared_directives(tcb: &Context<'_, '_, '_>) -> DeclaredDirectives {
        let is_declared = |OpIndex { scope, index }: OpIndex| {
            let op = &tcb.scopes[scope.0 as usize].op_queue[index as usize];
            matches!(op, QueuedOp::Done(Some(_)))
        };
        let ops = tcb.directive_ops.iter().filter(|(_, op)| is_declared(**op));
        ops.map(|(directive, _)| *directive).collect()
    }

    fn let_declaration_op(self, tcb: &Context<'_, '_, '_>, name: &str) -> Option<OpIndex> {
        let mut current = Some(self);
        while let Some(Self(index)) = current {
            let scope = &tcb.scopes[index as usize];
            if let Some(&(op, _)) = scope.let_decl_op_map.get(name) {
                return Some(op);
            }
            current = scope.parent;
        }
        None
    }

    /// Add a statement to this scope.
    pub(crate) fn add_statement(self, tcb: &mut Context<'_, '_, '_>, statement: TcbExpr) {
        self.data(tcb).statements.push(statement.into_statement());
    }

    /// Get the statements. They are taken from the scope.
    pub(crate) fn render(self, tcb: &mut Context<'_, '_, '_>) -> Vec<TcbExpr> {
        // Optional statements cannot be skipped when we are generating the TCB for use by the
        // TemplateTypeChecker.
        let skip_optional = !tcb.config.enable_template_type_checker;
        for index in 0..offset(self.data(tcb).op_queue.len()) {
            execute_op(tcb, OpIndex { scope: self, index }, skip_optional);
        }
        std::mem::take(&mut self.data(tcb).statements)
    }

    /// The guard of the scope, without those of parent scopes.
    pub(crate) fn guard<'c>(self, tcb: &'c Context<'_, '_, '_>) -> Option<&'c Guard> {
        tcb.scopes[self.0 as usize].guard.as_ref()
    }

    /// Appends an expression of all template guards that apply to this scope to `out`, including
    /// those of parent scopes. If no guards have been applied, it appends nothing and returns
    /// `false`.
    pub(crate) fn push_guards(self, tcb: &Context<'_, '_, '_>, out: &mut String) -> bool {
        let mut guards = Vec::new();
        let mut current = Some(self);
        while let Some(scope) = current {
            guards.extend(scope.guard(tcb));
            current = tcb.scopes[scope.0 as usize].parent;
        }
        // It is important that the parent guard is used as left operand, given that it may provide
        // narrowing that is required for this scope's guard to be valid.
        let guards_from_outside = guards.iter().rev().copied();
        push_guards(out, guards_from_outside, Precedence::And, tcb.config.changes);
        !guards.is_empty()
    }

    /// Returns whether a `@let` declaration is defined locally within the current scope.
    pub(crate) fn is_local(self, tcb: &Context<'_, '_, '_>, node: &R3LetDeclaration<'_>) -> bool {
        tcb.scopes[self.0 as usize].let_decl_op_map.contains_key(node.name.as_str())
    }

    fn append_node<'t, 'a>(self, tcb: &mut Context<'_, 't, 'a>, node: &'t R3Node<'a>) {
        match node {
            R3Node::Element(node) => {
                let op = self.push_op(tcb, TcbElementOp { element: node });
                tcb.node_ops.insert(NodeKey::of(&**node), op);
                let owner = DirectiveOwner::Element(node);
                let directives = tcb.get_directives_of_node(owner);
                self.append_content_projection_check_op(tcb, directives.as_ref(), &node.children);
                self.append_directives_and_inputs_of_element(tcb, node, directives.as_ref());
                self.append_outputs_of_element_like_node(
                    tcb,
                    owner,
                    directives,
                    Some(&node.inputs),
                    &node.outputs,
                );
                self.append_selectorless_directives(tcb, &node.directives);
                self.append_nodes(tcb, &node.children);
                self.check_and_append_references_of_node(tcb, owner, &node.references);
            }
            R3Node::Template(node) => {
                // Template children are rendered in a child scope.
                let owner = DirectiveOwner::Template(node);
                let directives = tcb.get_directives_of_node(owner);
                if let Some(directives) = &directives {
                    self.append_directives_and_inputs_of_element_like_node(tcb, owner, directives);
                }
                self.append_unclaimed_inputs_of_template(tcb, node, directives.as_ref());
                self.append_outputs_of_element_like_node(
                    tcb,
                    owner,
                    directives,
                    Some(&node.inputs),
                    &node.outputs,
                );
                self.append_selectorless_directives(tcb, &node.directives);
                let op = self.push_op(tcb, TcbTemplateContextOp);
                tcb.node_ops.insert(NodeKey::of(&**node), op);
                if tcb.config.check_template_bodies {
                    self.push_op(tcb, TcbTemplateBodyOp { template: node });
                } else if tcb.config.always_check_schema_in_template_bodies {
                    self.append_deep_schema_checks(tcb, &node.children);
                }
                self.check_and_append_references_of_node(tcb, owner, &node.references);
            }
            R3Node::Component(node) => self.append_component_node(tcb, node),
            R3Node::DeferredBlock(node) => self.append_deferred_block(tcb, node),
            R3Node::IfBlock(block) => {
                self.push_op(tcb, TcbIfBlockOp { block });
            }
            R3Node::BoundaryBlock(block) => {
                self.push_op(tcb, TcbBoundaryOp { block });
            }
            R3Node::SwitchBlock(block) => {
                self.push_op(tcb, TcbSwitchOp { block });
            }
            R3Node::ForLoopBlock(block) => {
                self.push_op(tcb, TcbForOfOp { block });
                if let Some(empty) = &block.empty
                    && tcb.config.check_control_flow_bodies
                {
                    self.append_nodes(tcb, &empty.children);
                }
            }
            R3Node::BoundText(node) => {
                self.push_op(tcb, TcbExpressionOp { expression: &node.value });
            }
            R3Node::Icu(node) => self.append_icu_expressions(tcb, node),
            R3Node::Content(node) => self.append_nodes(tcb, &node.children),
            R3Node::LetDeclaration(node) => {
                let op = self.push_op(tcb, TcbLetDeclarationOp { node });
                if self.is_local(tcb, node) {
                    tcb.oob_recorder.conflicting_declaration(tcb.id, node);
                } else {
                    self.data(tcb).let_decl_op_map.insert(node.name.as_str(), (op, node));
                }
            }
            R3Node::HostElement(node) => self.append_host_element(tcb, node),
            _ => {}
        }
    }

    /// Appends the children of a node.
    fn append_nodes<'t, 'a>(self, tcb: &mut Context<'_, 't, 'a>, children: &'t [R3Node<'a>]) {
        for child in children {
            self.append_node(tcb, child);
        }
    }

    fn check_and_append_references_of_node<'t, 'a>(
        self,
        tcb: &mut Context<'_, 't, 'a>,
        host: DirectiveOwner<'t, 'a>,
        references: &'t [R3Reference<'a>],
    ) {
        for reference in references {
            let op = match tcb.get_reference_target(reference) {
                None => {
                    // The reference is invalid if it doesn't have a target, so report it as an
                    // error.
                    tcb.oob_recorder.missing_reference_target(tcb.id, reference);

                    // Any usages of the invalid reference will be resolved to a variable of type
                    // any.
                    self.push_op(tcb, TcbInvalidReferenceOp)
                }
                Some(TcbReferenceTarget::Node(target)) => {
                    let target = TcbReferenceOpTarget::Node(target);
                    self.push_op(tcb, TcbReferenceOp { node: reference, target })
                }
                Some(TcbReferenceTarget::Directive { directive, .. }) => {
                    let target = TcbReferenceOpTarget::Directive { host, directive };
                    self.push_op(tcb, TcbReferenceOp { node: reference, target })
                }
            };
            self.register_variable(tcb, reference.into(), op);
        }
    }

    fn append_directives_and_inputs_of_element<'t, 'a>(
        self,
        tcb: &mut Context<'_, 't, 'a>,
        node: &'t R3Element<'a>,
        directives: Option<&TcbDirectives<'t>>,
    ) {
        let owner = DirectiveOwner::Element(node);
        // Don't resolve directives when selectorless is enabled and treat all the inputs on the
        // element as unclaimed. In selectorless the inputs are defined either in component or
        // directive nodes.
        let checks_dom_schema = if let Some(directives) = directives {
            self.append_directives_and_inputs_of_element_like_node(tcb, owner, directives);
            true
        } else {
            // If there are no directives, then all inputs are unclaimed inputs, so queue an
            // operation to add them if needed.
            //
            // Skip DOM schema checks for elements matched as foreign components.
            // An element can never match both an Angular directive and a foreign component
            // without throwing a fatal error, so we are guaranteed that directives is empty
            // and we only need to intercept in this directiveless block.
            tcb.bound_target.get_foreign_component(node).is_none()
        };

        // The operations to check any unclaimed inputs.
        //
        // Check the element against the DOM schema unless it is matched by an Angular component
        // or by a directive that explicitly targets the element's tag name (such as
        // `<router-outlet>`). Directives that only match attributes (like `[formControl]`) do not
        // claim the element name.
        let check_element = requires_unknown_element_check(tcb, node, directives.map(|all| &**all));
        let claimed = Claimed(directives.cloned());
        self.push_op(
            tcb,
            TcbUnclaimedInputsOp { inputs: &node.inputs, target: owner, claimed: claimed.clone() },
        );
        if checks_dom_schema {
            let element = SchemaElement::Element(node);
            self.push_op(tcb, TcbDomSchemaCheckerOp { element, check_element, claimed });
        }
    }

    /// The operations to check the unclaimed inputs of an explicit `<ng-template>`.
    fn append_unclaimed_inputs_of_template<'t, 'a>(
        self,
        tcb: &mut Context<'_, 't, 'a>,
        node: &'t R3Template<'a>,
        directives: Option<&TcbDirectives<'t>>,
    ) {
        let config = tcb.config;
        if !config.check_type_of_ng_template_bindings
            || !is_explicit_ng_template(node.tag_name.as_deref(), config.changes)
        {
            return;
        }
        let claimed = Claimed(directives.cloned());
        let target = DirectiveOwner::Template(node);
        self.push_op(
            tcb,
            TcbUnclaimedInputsOp { inputs: &node.inputs, target, claimed: claimed.clone() },
        );
        // `ng-template` has no DOM properties, so if no directive matched the node at all, all of
        // its bindings are reported against the schema (e.g. a directive that is missing from the
        // component's `imports`).
        let element = SchemaElement::NgTemplate(node);
        self.push_op(tcb, TcbDomSchemaCheckerOp { element, check_element: false, claimed });
    }

    /// The part of `appendDirectivesAndInputsOfElementLikeNode` for the directives, of which there
    /// are some.
    fn append_directives_and_inputs_of_element_like_node<'t, 'a>(
        self,
        tcb: &mut Context<'_, 't, 'a>,
        node: DirectiveOwner<'t, 'a>,
        directives: &TcbDirectives<'t>,
    ) {
        if tcb.config.changes.has(Change::ConflictingHostDirectiveBindings) {
            report_conflicting_bindings(tcb, node);
        }
        report_eagerly_used_deferred_directives(tcb, node, directives);

        if let DirectiveOwner::Element(element) = node
            && tcb.config.changes.has(Change::MultipleMatchingComponents)
        {
            let mut components = directives.iter().filter(|directive| directive.is_component);
            if components.nth(1).is_some() {
                let components = directives.iter().filter(|directive| directive.is_component);
                let names: Vec<_> = components.map(|directive| directive.name).collect();
                tcb.oob_recorder.multiple_matching_components(tcb.id, element, &names);
            }
        }

        for (index, directive) in directives.iter().enumerate() {
            self.append_directive_inputs(tcb, directive, node, directives, index);
        }
    }

    fn append_outputs_of_element_like_node<'t, 'a>(
        self,
        tcb: &mut Context<'_, 't, 'a>,
        node: DirectiveOwner<'t, 'a>,
        directives: Option<TcbDirectives<'t>>,
        inputs: Option<&'t [R3BoundAttribute<'a>]>,
        outputs: &'t [R3BoundEvent<'a>],
    ) {
        // Don't resolve directives when selectorless is enabled and treat all the outputs on the
        // element as unclaimed. In selectorless the outputs are defined either in component or
        // directive nodes.
        let Some(directives) = directives else {
            // If there are no directives, then all outputs are unclaimed outputs, so queue an
            // operation to add them if needed.
            if matches!(node, DirectiveOwner::Element(_) | DirectiveOwner::HostElement(_)) {
                self.push_op(
                    tcb,
                    TcbUnclaimedOutputsOp {
                        target: node,
                        outputs,
                        inputs,
                        claimed: Claimed(None),
                        has_directives: false,
                        has_component: false,
                    },
                );
            }
            return;
        };

        // Queue operations for all directives to check the relevant outputs for a directive.
        for &dir in directives.iter() {
            self.push_op(tcb, TcbDirectiveOutputsOp { node, inputs, outputs, dir });
        }

        // After expanding the directives, we might need to queue an operation to check any
        // unclaimed outputs.
        if matches!(node, DirectiveOwner::Element(_) | DirectiveOwner::HostElement(_)) {
            let has_component = directives.iter().any(|directive| directive.is_component);
            self.push_op(
                tcb,
                TcbUnclaimedOutputsOp {
                    target: node,
                    outputs,
                    inputs,
                    claimed: Claimed(Some(directives)),
                    has_directives: true,
                    has_component,
                },
            );
        }
    }

    fn append_inputs_of_selectorless_node<'t, 'a>(
        self,
        tcb: &mut Context<'_, 't, 'a>,
        node: DirectiveOwner<'t, 'a>,
        directives: &TcbDirectives<'t>,
    ) {
        for (index, directive) in directives.iter().enumerate() {
            self.append_directive_inputs(tcb, directive, node, directives, index);
        }
        let claimed = Claimed(Some(Rc::clone(directives)));

        report_conflicting_bindings(tcb, node);

        // In selectorless all directive inputs have to be claimed.
        match node {
            DirectiveOwner::Directive(node) => {
                for input in &node.inputs {
                    if !claimed.has_input(&input.name) {
                        tcb.oob_recorder.unclaimed_directive_binding(tcb.id, node, input.into());
                    }
                }
                for attribute in &node.attributes {
                    if !claimed.has_input(&attribute.name) {
                        let binding = attribute.into();
                        tcb.oob_recorder.unclaimed_directive_binding(tcb.id, node, binding);
                    }
                }
            }
            DirectiveOwner::Component(component) => {
                let check_element = component.tag_name.is_some();
                let element = SchemaElement::Component(component);
                self.push_op(
                    tcb,
                    TcbUnclaimedInputsOp {
                        inputs: &component.inputs,
                        target: node,
                        claimed: claimed.clone(),
                    },
                );
                self.push_op(tcb, TcbDomSchemaCheckerOp { element, check_element, claimed });
            }
            _ => {}
        }
    }

    fn append_outputs_of_selectorless_node<'t, 'a>(
        self,
        tcb: &mut Context<'_, 't, 'a>,
        node: DirectiveOwner<'t, 'a>,
        directives: TcbDirectives<'t>,
    ) {
        let (inputs, outputs) = (Some(inputs_of(node)), outputs_of(node));
        for &dir in directives.iter() {
            self.push_op(tcb, TcbDirectiveOutputsOp { node, inputs, outputs, dir });
        }
        let claimed = Claimed(Some(directives));

        // In selectorless all directive outputs have to be claimed.
        if let DirectiveOwner::Directive(node) = node {
            for output in outputs {
                if !claimed.has_output(&output.name) {
                    tcb.oob_recorder.unclaimed_directive_binding(tcb.id, node, output.into());
                }
            }
        } else {
            self.push_op(
                tcb,
                TcbUnclaimedOutputsOp {
                    target: node,
                    outputs,
                    inputs,
                    claimed,
                    has_directives: false,
                    has_component: false,
                },
            );
        }
    }

    fn append_directive_inputs<'t, 'a>(
        self,
        tcb: &mut Context<'_, 't, 'a>,
        dir: &'t TcbDirectiveMetadata<'t>,
        node: DirectiveOwner<'t, 'a>,
        all_directive_matches: &[&'t TcbDirectiveMetadata<'t>],
        directive_index: usize,
    ) {
        let changes = tcb.config.changes;
        let is_form_control = is_form_control(all_directive_matches, changes);
        let custom_form_control_type =
            if is_form_control { get_custom_field_directive_type(dir) } else { None };

        let op =
            directive_op(tcb, dir, node, custom_form_control_type, Some(offset(directive_index)));
        let op = self.push_op(tcb, op);
        tcb.directive_ops.insert((node.key(), dir.id), op);

        if let Some(node) = native_field(dir, node, all_directive_matches, changes) {
            let is_type = |name: &str| node.name == "input" && name == "type";
            let input_type = node
                .attributes
                .iter()
                .find(|attribute| is_type(&attribute.name))
                .map(|attribute| attribute.value.as_str())
                .filter(|value| !value.is_empty());
            if input_type == Some("radio") {
                self.push_op(tcb, TcbNativeRadioButtonFieldOp { node });
            } else {
                self.push_op(tcb, TcbNativeFieldOp { node, input_type });
            }
        }

        self.push_op(
            tcb,
            TcbDirectiveInputsOp { node, dir, is_form_control, custom_form_control_type },
        );
    }

    fn append_selectorless_directives<'t, 'a>(
        self,
        tcb: &mut Context<'_, 't, 'a>,
        directives: &'t [R3Directive<'a>],
    ) {
        for directive in directives {
            // Check that the directive exists.
            if !tcb.bound_target.referenced_directive_exists(&directive.name) {
                let node = NamedDependencyNode::Directive(directive);
                tcb.oob_recorder.missing_named_template_dependency(tcb.id, node);
                continue;
            }

            // Check that the class is a directive class.
            let node = DirectiveOwner::Directive(directive);
            let directives = tcb.get_directives_of_node(node).filter(|directives| {
                directives
                    .iter()
                    .all(|directive| !directive.is_component && directive.is_standalone)
            });
            let Some(directives) = directives else {
                let node = NamedDependencyNode::Directive(directive);
                tcb.oob_recorder.incorrect_template_dependency_type(tcb.id, node);
                continue;
            };

            // Only the directives that were brought in by this specific directive.
            self.append_inputs_of_selectorless_node(tcb, node, &directives);
            self.append_outputs_of_selectorless_node(tcb, node, directives);
            self.check_and_append_references_of_node(tcb, node, &directive.references);
        }
    }

    fn append_deep_schema_checks<'t, 'a>(
        self,
        tcb: &mut Context<'_, 't, 'a>,
        nodes: &'t [R3Node<'a>],
    ) {
        for node in nodes {
            match node {
                R3Node::Element(node) => {
                    let mut directives = tcb.get_directives_of_node(DirectiveOwner::Element(node));
                    for directive in &node.directives {
                        let owner = DirectiveOwner::Directive(directive);
                        if let Some(more) = tcb.get_directives_of_node(owner) {
                            let all = directives.iter().flat_map(|all| all.iter());
                            directives = Some(all.chain(more.iter()).copied().collect());
                        }
                    }
                    if tcb.bound_target.get_foreign_component(node).is_none() {
                        let check_element =
                            requires_unknown_element_check(tcb, node, directives.as_deref());
                        let element = SchemaElement::Element(node);
                        let claimed = Claimed(directives);
                        self.push_op(
                            tcb,
                            TcbDomSchemaCheckerOp { element, check_element, claimed },
                        );
                    }
                    self.append_deep_schema_checks(tcb, &node.children);
                }
                R3Node::Template(node) => {
                    let config = tcb.config;
                    if config.check_type_of_ng_template_bindings
                        && is_explicit_ng_template(node.tag_name.as_deref(), config.changes)
                    {
                        let claimed =
                            Claimed(tcb.get_directives_of_node(DirectiveOwner::Template(node)));
                        let element = SchemaElement::NgTemplate(node);
                        self.push_op(
                            tcb,
                            TcbDomSchemaCheckerOp { element, check_element: false, claimed },
                        );
                    }
                    self.append_deep_schema_checks(tcb, &node.children);
                }
                _ => {}
            }
        }
    }

    fn append_icu_expressions<'t, 'a>(self, tcb: &mut Context<'_, 't, 'a>, node: &'t R3Icu<'a>) {
        for (_, variable) in &node.vars {
            self.push_op(tcb, TcbExpressionOp { expression: &variable.value });
        }
        for (_, placeholder) in &node.placeholders {
            if let R3IcuPlaceholder::BoundText(text) = placeholder {
                self.push_op(tcb, TcbExpressionOp { expression: &text.value });
            }
        }
    }

    fn append_content_projection_check_op<'t, 'a>(
        self,
        tcb: &mut Context<'_, 't, 'a>,
        directives: Option<&TcbDirectives<'t>>,
        children: &'t [R3Node<'a>],
    ) {
        if tcb.config.control_flow_preventing_content_projection == DiagnosticSeverity::Suppress {
            return;
        }
        let Some(directives) = directives else { return };
        let Some(meta) = directives.iter().find(|directive| directive.is_component) else { return };
        let Some(selectors) = meta.ng_content_selectors.as_deref() else { return };

        // We don't need to generate anything for components that don't have projection slots, or
        // they only have one catch-all slot (represented by `*`).
        if selectors.is_empty() || selectors == ["*"] {
            return;
        }
        self.push_op(
            tcb,
            TcbControlFlowContentProjectionOp {
                children,
                ng_content_selectors: selectors,
                component_name: meta.name,
            },
        );
    }

    fn append_component_node<'t, 'a>(
        self,
        tcb: &mut Context<'_, 't, 'a>,
        node: &'t R3Component<'a>,
    ) {
        // Check that the referenced class exists.
        if !tcb.bound_target.referenced_directive_exists(&node.component_name) {
            let node = NamedDependencyNode::Component(node);
            tcb.oob_recorder.missing_named_template_dependency(tcb.id, node);
            return;
        }

        // Check that the class is a component.
        let owner = DirectiveOwner::Component(node);
        let directives = tcb.get_directives_of_node(owner).filter(|directives| {
            directives.iter().any(|directive| directive.is_component && directive.is_standalone)
        });
        let Some(directives) = directives else {
            let node = NamedDependencyNode::Component(node);
            tcb.oob_recorder.incorrect_template_dependency_type(tcb.id, node);
            return;
        };

        let op = self.push_op(tcb, TcbComponentNodeOp { component: node });
        tcb.node_ops.insert(NodeKey::of(node), op);
        self.append_content_projection_check_op(tcb, Some(&directives), &node.children);
        self.append_inputs_of_selectorless_node(tcb, owner, &directives);
        self.append_outputs_of_selectorless_node(tcb, owner, directives);
        self.append_selectorless_directives(tcb, &node.directives);
        self.append_nodes(tcb, &node.children);
        self.check_and_append_references_of_node(tcb, owner, &node.references);
    }

    fn append_deferred_block<'t, 'a>(
        self,
        tcb: &mut Context<'_, 't, 'a>,
        block: &'t R3DeferredBlock<'a>,
    ) {
        self.append_deferred_triggers(tcb, block, &block.triggers);
        self.append_deferred_triggers(tcb, block, &block.prefetch_triggers);

        // Only the `when` hydration trigger needs to be checked.
        if let Some(when) = &block.hydrate_triggers.when {
            self.push_op(tcb, TcbConditionOp { expression: &when.value });
        }

        self.append_nodes(tcb, &block.children);
        if let Some(placeholder) = &block.placeholder {
            self.append_nodes(tcb, &placeholder.children);
        }
        if let Some(loading) = &block.loading {
            self.append_nodes(tcb, &loading.children);
        }
        if let Some(error) = &block.error {
            self.append_nodes(tcb, &error.children);
        }
    }

    fn append_deferred_triggers<'t, 'a>(
        self,
        tcb: &mut Context<'_, 't, 'a>,
        block: &'t R3DeferredBlock<'a>,
        triggers: &'t R3DeferredBlockTriggers<'a>,
    ) {
        if let Some(when) = &triggers.when {
            self.push_op(tcb, TcbConditionOp { expression: &when.value });
        }
        if let Some(options) = triggers.viewport.as_ref().and_then(|on| on.options.as_ref()) {
            self.push_op(tcb, TcbIntersectionObserverOp { options });
        }
        if let Some(hover) = &triggers.hover {
            validate_reference_based_deferred_trigger(tcb, block, hover.into());
        }
        if let Some(interaction) = &triggers.interaction {
            validate_reference_based_deferred_trigger(tcb, block, interaction.into());
        }
        if let Some(viewport) = &triggers.viewport {
            validate_reference_based_deferred_trigger(tcb, block, viewport.into());
        }
    }

    fn append_host_element<'t, 'a>(
        self,
        tcb: &mut Context<'_, 't, 'a>,
        element: &'t R3HostElement<'a>,
    ) {
        let node = DirectiveOwner::HostElement(element);
        let op = self.push_op(tcb, TcbHostElementOp { element });
        let has_own_outputs = tcb.config.changes.has(Change::HostListenersOfOwnOutputs);
        let directives = tcb.get_directives_of_node(node).filter(|_| has_own_outputs);
        for directive in directives.iter().flat_map(|all| all.iter()) {
            let directive_op = directive_op(tcb, directive, node, None, None);
            let directive_op = self.push_op(tcb, directive_op);
            tcb.directive_ops.insert((node.key(), directive.id), directive_op);
        }
        tcb.node_ops.insert(node.key(), op);
        self.push_op(
            tcb,
            TcbUnclaimedInputsOp {
                inputs: &element.bindings,
                target: node,
                claimed: Claimed(None),
            },
        );
        self.push_op(
            tcb,
            TcbDomSchemaCheckerOp {
                element: SchemaElement::HostElement(element),
                check_element: false,
                claimed: Claimed(None),
            },
        );
        let listeners = &element.listeners;
        self.append_outputs_of_element_like_node(tcb, node, directives, None, listeners);
    }
}

/// Gets the type of a for loop context variable by its value
/// (`Scope.getForLoopContextVariableTypes`).
fn for_loop_context_variable_type(value: &str) -> Option<&'static str> {
    match value {
        "$first" | "$last" | "$even" | "$odd" => Some("boolean"),
        "$index" | "$count" => Some("number"),
        _ => None,
    }
}

fn offset(index: usize) -> u32 {
    u32::try_from(index).unwrap_or(u32::MAX)
}

/// Executes the operation of a node and returns its result.
///
/// Upstream throws if there is no operation, or no result. That happens for a reference on a
/// component that is not one, which is reported when it is appended, and for a reference to a host
/// directive that two matched directives have: its variable gets the least narrow type here.
fn resolve_op(tcb: &mut Context<'_, '_, '_>, op: Option<OpIndex>) -> TcbIdentifier {
    op.and_then(|op| execute_op(tcb, op, false)).unwrap_or(TcbIdentifier::CircularFallback)
}

/// Execute a particular operation in the queue of its scope.
///
/// This replaces the operation in the queue with the result of execution (once done) and also
/// protects against a circular dependency from the operation to itself by temporarily setting the
/// operation's result to a special expression.
fn execute_op(
    tcb: &mut Context<'_, '_, '_>,
    op: OpIndex,
    skip_optional: bool,
) -> Option<TcbIdentifier> {
    let OpIndex { scope, index } = op;
    let queued = &mut scope.data(tcb).op_queue[index as usize];
    let fallback = match queued {
        QueuedOp::Done(result) => return *result,
        QueuedOp::Pending(op) if skip_optional && op.is_optional() => return None,
        QueuedOp::Pending(op) => op.circular_fallback(),
    };

    // Set the result of the operation in the queue to its circular fallback. If executing this
    // operation results in a circular dependency, this will prevent an infinite loop and allow for
    // the resolution of such cycles.
    let QueuedOp::Pending(op) = std::mem::replace(queued, fallback) else { return None };
    let result = op.execute(tcb, scope);
    // Once the operation has finished executing, it's safe to cache the real result.
    scope.data(tcb).op_queue[index as usize] = QueuedOp::Done(result);
    result
}

/// The operation that declares an instance of a directive (`getDirectiveOp`).
fn directive_op<'t, 'a>(
    tcb: &Context<'_, 't, 'a>,
    dir: &'t TcbDirectiveMetadata<'t>,
    node: DirectiveOwner<'t, 'a>,
    custom_form_control_type: Option<CustomFormControlType>,
    directive_index: Option<u32>,
) -> AnyOp<'t, 'a> {
    let is_added = |added| matches!(added, AddedTypeCtor::Member | AddedTypeCtor::Export { .. });
    let has_type_ctor = !dir.requires_inline_type_ctor
        || tcb.config.use_inline_type_constructors
        || dir.added_type_ctor.is_some_and(is_added);
    if dir.is_generic && has_type_ctor {
        // For generic directives, we use a type constructor to infer types. If a directive requires
        // an inline type constructor, then inlining must be available to use the
        // `TcbDirectiveCtorOp`. If not we, we fallback to using `any` – see below.
        return TcbDirectiveCtorOp { node, dir, custom_form_control_type, directive_index }.into();
    }

    // The most common case is that when a directive is not generic, we use the normal
    // `TcbDirectiveTypeOp`.
    //
    // If inlining is not available, then we give up on inferring the generic params, and use `any`
    // type for the directive's generic parameters.
    TcbDirectiveTypeOp { node, dir, directive_index }.into()
}

/// Reports directives that were defer-loaded (included into `@Component.deferredImports`), but
/// used on a node outside of a `@defer` block, or in another one than they are declared for.
fn report_eagerly_used_deferred_directives<'t, 'a>(
    tcb: &mut Context<'_, 't, 'a>,
    node: DirectiveOwner<'t, 'a>,
    directives: &[&'t TcbDirectiveMetadata<'t>],
) {
    let by_block = tcb.config.changes.has(Change::DeferredImportsByBlock);
    let element = match node {
        DirectiveOwner::Element(node) => node.into(),
        DirectiveOwner::Template(node) if by_block => node.into(),
        _ => return,
    };
    let enclosing_blocks = tcb.bound_target.get_defer_blocks_of_node(node);
    // Before, it was one error for the element.
    let limit = if by_block { directives.len() } else { 1 };
    let deferred = directives.iter().filter(|directive| directive.is_explicitly_deferred);
    for dir_meta in deferred.take(limit) {
        let (current_block_name, declared_blocks) = match enclosing_blocks.last() {
            None => (None, None),
            Some(innermost) => {
                let Some(blocks) = dir_meta.deferred_blocks.as_deref() else { continue };
                let mut names = enclosing_blocks.iter().filter_map(|b| b.defined_name.as_deref());
                if names.any(|name| blocks.contains(&name)) {
                    continue;
                }
                (Some(innermost.defined_name.as_deref().unwrap_or("unnamed")), Some(blocks))
            }
        };
        tcb.oob_recorder.deferred_component_used_eagerly(
            tcb.id,
            element,
            dir_meta,
            current_block_name,
            declared_blocks,
        );
    }
}

fn validate_reference_based_deferred_trigger<'t, 'a>(
    tcb: &mut Context<'_, 't, 'a>,
    block: &'t R3DeferredBlock<'a>,
    trigger: ElementTrigger<'t, 'a>,
) {
    if trigger.reference().is_some() {
        if tcb.bound_target.get_deferred_trigger_target(block, trigger).is_none() {
            tcb.oob_recorder.inaccessible_deferred_trigger_element(tcb.id, trigger);
        }
        return;
    }

    let Some(placeholder) = &block.placeholder else {
        tcb.oob_recorder.defer_implicit_trigger_missing_placeholder(tcb.id, trigger);
        return;
    };

    // Skip over empty text nodes if the host doesn't preserve whitespaces.
    let mut root_nodes = placeholder.children.iter().filter(|child| match child {
        R3Node::Text(text) => {
            tcb.host_preserve_whitespaces || !text.value.chars().all(is_js_whitespace)
        }
        // Upstream has no such node here.
        R3Node::Comment(_) => false,
        _ => true,
    });
    // More than one root node is invalid.
    if !matches!((root_nodes.next(), root_nodes.next()), (Some(R3Node::Element(_)), None)) {
        tcb.oob_recorder.defer_implicit_trigger_invalid_placeholder(tcb.id, trigger);
    }
}

/// Reports the inputs and outputs of host directives that have conflicting names.
fn report_conflicting_bindings<'t, 'a>(
    tcb: &mut Context<'_, 't, 'a>,
    node: DirectiveOwner<'t, 'a>,
) {
    for binding in tcb.bound_target.get_conflicting_host_directive_bindings(node) {
        tcb.oob_recorder.conflicting_host_directive_binding(
            tcb.id,
            node,
            tcb.bound_target.directive(binding.directive).name,
            binding.kind,
            binding.class_property_name,
            &binding.conflicting_aliases,
        );
    }
}

fn requires_unknown_element_check(
    tcb: &Context<'_, '_, '_>,
    node: &R3Element<'_>,
    directives: Option<&[&TcbDirectiveMetadata<'_>]>,
) -> bool {
    let Some(directives) = directives else { return true };
    if !tcb.config.check_unknown_elements {
        return false;
    }
    !directives
        .iter()
        .any(|directive| directive.is_component || matches_tag_name(directive.selector, &node.name))
}

fn matches_tag_name(selector: Option<&str>, tag_name: &str) -> bool {
    let Some(selector) = selector else { return false };
    let name = split_ns_name(tag_name).1.to_lowercase();
    let selectors = CssSelector::parse(selector);
    let mut elements = selectors.iter().filter_map(|selector| selector.element.as_deref());
    elements.any(|element| element.to_lowercase() == name)
}
