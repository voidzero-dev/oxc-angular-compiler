//! Ported from `@angular/compiler`, `src/typecheck/oob.ts`.

use oxc_angular_binder::offsets::OffsetMap;
use oxc_angular_binder::t2_api::{
    BindingKind, BindingNode, DirectiveOwner, ElementOrTemplate, ElementTrigger,
};
use oxc_angular_compiler::ast::expression::{AbsoluteSourceSpan, BindingPipe, PropertyRead};
use oxc_angular_compiler::ast::r3::{
    R3BoundAttribute, R3BoundEvent, R3BoundaryBlock, R3Component, R3Directive, R3Element,
    R3ForLoopBlock, R3ForLoopBlockEmpty, R3IfBlockBranch, R3LetDeclaration, R3Reference,
    R3SwitchBlockCaseGroup, R3Variable,
};

use crate::api::{TcbDirectiveMetadata, TypeCheckId};

/// Categories of diagnostics that can be reported by a `OutOfBandDiagnosticRecorder`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OutOfBandDiagnosticCategory {
    /// An error.
    Error,
    /// A warning.
    Warning,
}

/// The directive or element on one side of a two-way binding.
#[derive(Clone, Copy, Debug)]
pub enum TwoWayBindingConsumer<'n, 't, 'a> {
    /// A directive, of which only the name, the class and the kind are used.
    Directive(&'n TcbDirectiveMetadata<'t>),
    /// The element itself.
    Element(&'n R3Element<'a>),
}

/// A control flow node that keeps its contents from being projected.
#[derive(Clone, Copy, Debug)]
pub enum ControlFlowNode<'n, 'a> {
    /// A branch of an `@if`.
    IfBlockBranch(&'n R3IfBlockBranch<'a>),
    /// The `@case`s before a body. Upstream's type says `SwitchBlockCase`, but its code passes this.
    SwitchBlockCaseGroup(&'n R3SwitchBlockCaseGroup<'a>),
    /// A `@for`.
    ForLoopBlock(&'n R3ForLoopBlock<'a>),
    /// An `@empty`.
    ForLoopBlockEmpty(&'n R3ForLoopBlockEmpty<'a>),
    /// A `@boundary`.
    BoundaryBlock(&'n R3BoundaryBlock<'a>),
}

/// A node that names a dependency of a selectorless template.
#[derive(Clone, Copy, Debug)]
pub enum NamedDependencyNode<'n, 'a> {
    /// `<Name>`.
    Component(&'n R3Component<'a>),
    /// `@Name`.
    Directive(&'n R3Directive<'a>),
}

/// Collects diagnostics on problems which occur in the template which aren't directly sourced
/// from type check blocks.
///
/// During the creation of a type check block, the template is traversed and the
/// `OutOfBandDiagnosticRecorder` is called to record cases when a correct interpretation for the
/// template cannot be found. These operations create diagnostics which are stored by the
/// recorder for later display.
///
/// Every method gets the type-checking ID of the template (or host element) first. The nodes have
/// spans of the AST, so an implementation needs the template's `OffsetMap`. It should make its
/// message at once, because it cannot keep the nodes: their lifetimes are those of the call.
pub trait OutOfBandDiagnosticRecorder {
    /// Reports a `#ref="target"` expression in the template for which a target directive could not
    /// be found.
    fn missing_reference_target(&mut self, id: TypeCheckId<'_>, reference: &R3Reference<'_>);

    /// Reports usage of a `| pipe` expression in the template for which the named pipe could not
    /// be found.
    ///
    /// `is_standalone` tells whether the host component is standalone.
    ///
    /// Pipes are the only nodes here that can also be in a host binding. Upstream reads their spans
    /// as positions in the template even so. `offsets` are those of whichever has the pipe.
    fn missing_pipe(
        &mut self,
        id: TypeCheckId<'_>,
        ast: &BindingPipe<'_>,
        offsets: &OffsetMap,
        is_standalone: bool,
    );

    /// Reports usage of a pipe imported via `@Component.deferredImports` outside
    /// of a `@defer` block in a template.
    ///
    /// `current_block_name` is the innermost block around it, and `declared_blocks` are the blocks
    /// it may be used in; both only for imports that are given per block. For `offsets` see
    /// [`missing_pipe`](Self::missing_pipe).
    fn deferred_pipe_used_eagerly(
        &mut self,
        id: TypeCheckId<'_>,
        ast: &BindingPipe<'_>,
        offsets: &OffsetMap,
        current_block_name: Option<&str>,
        declared_blocks: Option<&[&str]>,
    );

    /// Reports usage of a component/directive imported via `@Component.deferredImports` outside
    /// of a `@defer` block in a template.
    ///
    /// `element` hosts the directive. For the last two see
    /// [`deferred_pipe_used_eagerly`](Self::deferred_pipe_used_eagerly).
    fn deferred_component_used_eagerly(
        &mut self,
        id: TypeCheckId<'_>,
        element: ElementOrTemplate<'_, '_>,
        dir_meta: &TcbDirectiveMetadata<'_>,
        current_block_name: Option<&str>,
        declared_blocks: Option<&[&str]>,
    );

    /// Reports a duplicate declaration of a template variable.
    ///
    /// `first_decl` is the first variable declaration which uses the same name as `variable`.
    fn duplicate_template_var(
        &mut self,
        id: TypeCheckId<'_>,
        variable: &R3Variable<'_>,
        first_decl: &R3Variable<'_>,
    );

    /// Report a warning when structural directives support context guards, but the current
    /// type-checking configuration prohibits their usage.
    fn suboptimal_type_inference(&mut self, id: TypeCheckId<'_>, variables: &[&R3Variable<'_>]);

    /// Reports a split two way binding error message.
    fn split_two_way_binding(
        &mut self,
        id: TypeCheckId<'_>,
        input: &R3BoundAttribute<'_>,
        output: &R3BoundEvent<'_>,
        input_consumer: &TcbDirectiveMetadata<'_>,
        output_consumer: TwoWayBindingConsumer<'_, '_, '_>,
    );

    /// Reports required inputs that haven't been bound.
    fn missing_required_inputs(
        &mut self,
        id: TypeCheckId<'_>,
        element: DirectiveOwner<'_, '_>,
        directive_name: &str,
        is_component: bool,
        input_aliases: &[&str],
    );

    /// Reports accesses of properties that aren't available in a `for` block's tracking
    /// expression.
    fn illegal_for_loop_track_access(
        &mut self,
        id: TypeCheckId<'_>,
        block: &R3ForLoopBlock<'_>,
        access: &PropertyRead<'_>,
    );

    /// Reports deferred triggers that cannot access the element they're referring to.
    fn inaccessible_deferred_trigger_element(
        &mut self,
        id: TypeCheckId<'_>,
        trigger: ElementTrigger<'_, '_>,
    );

    /// Reports cases where control flow nodes prevent content projection.
    #[expect(clippy::too_many_arguments, reason = "upstream's parameters")]
    fn control_flow_preventing_content_projection(
        &mut self,
        id: TypeCheckId<'_>,
        category: OutOfBandDiagnosticCategory,
        projection_node: ElementOrTemplate<'_, '_>,
        component_name: &str,
        slot_selector: &str,
        control_flow_node: ControlFlowNode<'_, '_>,
        preserves_whitespaces: bool,
    );

    /// Reports cases where users are writing to `@let` declarations. `operation` is where the
    /// assignment or update is.
    fn illegal_write_to_let_declaration(
        &mut self,
        id: TypeCheckId<'_>,
        node: &PropertyRead<'_>,
        operation: AbsoluteSourceSpan,
        target: &R3LetDeclaration<'_>,
    );

    /// Reports cases where users are accessing an `@let` before it is defined.
    fn let_used_before_definition(
        &mut self,
        id: TypeCheckId<'_>,
        node: &PropertyRead<'_>,
        target: &R3LetDeclaration<'_>,
    );

    /// Reports a `@let` declaration that conflicts with another symbol in the same scope.
    fn conflicting_declaration(&mut self, id: TypeCheckId<'_>, current: &R3LetDeclaration<'_>);

    /// Reports that a named template dependency (e.g. `<Missing/>`) is not available.
    fn missing_named_template_dependency(
        &mut self,
        id: TypeCheckId<'_>,
        node: NamedDependencyNode<'_, '_>,
    );

    /// Reports that a template dependency of the wrong kind has been referenced at a specific
    /// position (e.g. `<SomeDirective/>`).
    fn incorrect_template_dependency_type(
        &mut self,
        id: TypeCheckId<'_>,
        node: NamedDependencyNode<'_, '_>,
    );

    /// Reports a binding inside directive syntax that does not match any of the inputs/outputs of
    /// the directive.
    fn unclaimed_directive_binding(
        &mut self,
        id: TypeCheckId<'_>,
        directive: &R3Directive<'_>,
        node: BindingNode<'_, '_>,
    );

    /// Reports that an implicit deferred trigger is set on a block that does not have a
    /// placeholder.
    fn defer_implicit_trigger_missing_placeholder(
        &mut self,
        id: TypeCheckId<'_>,
        trigger: ElementTrigger<'_, '_>,
    );

    /// Reports that an implicit deferred trigger is set on a block whose placeholder is not set up
    /// correctly (e.g. more than one root node).
    fn defer_implicit_trigger_invalid_placeholder(
        &mut self,
        id: TypeCheckId<'_>,
        trigger: ElementTrigger<'_, '_>,
    );

    /// Reports an unsupported binding on a form `FormField` node. `node` is an attribute, not an
    /// event.
    fn form_field_unsupported_binding(&mut self, id: TypeCheckId<'_>, node: BindingNode<'_, '_>);

    /// Reports that multiple components in the compilation scope match a given element.
    fn multiple_matching_components(
        &mut self,
        id: TypeCheckId<'_>,
        element: &R3Element<'_>,
        component_names: &[&str],
    );

    /// Reports that a host directive input/output has been exposed under multiple names.
    ///
    /// * `node` - Node on which the host directive was used.
    /// * `directive_name` - Name of the host directive.
    /// * `kind` - Type of the conflicting binding.
    /// * `class_property_name` - Name of the class member that declares the input/output.
    /// * `aliases` - Aliases under which the binding is exposed.
    fn conflicting_host_directive_binding(
        &mut self,
        id: TypeCheckId<'_>,
        node: DirectiveOwner<'_, '_>,
        directive_name: &str,
        kind: BindingKind,
        class_property_name: &str,
        aliases: &[&str],
    );
}
