//! Ported from `@angular/compiler`, `src/typecheck/ops/context.ts`, with the bound target of
//! `compiler-cli/src/ngtsc/typecheck/src/tcb_adapter.ts`.

use oxc_angular_binder::dom_element_schema::SchemaMetadata;
use oxc_angular_binder::offsets::OffsetMap;
use oxc_angular_binder::t2_api::{
    BindingConsumer, BindingNode, DirectiveOwner, ElementOrTemplate, ReferenceTarget,
};
use oxc_angular_binder::t2_binder::R3BoundTarget;
use oxc_angular_compiler::ast::r3::R3Reference;
use rustc_hash::FxHashMap;

use crate::api::{
    TcbDirectiveMetadata, TcbEnvironment, TcbPipeMetadata, TcbTypeCheckBlockMetadata, TypeCheckId,
    TypeCheckingConfig,
};
use crate::oob::OutOfBandDiagnosticRecorder;
use crate::schema::DomSchemaChecker;

/// Controls how generics for the component context class will be handled during TCB generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TcbGenericContextBehavior {
    /// References to generic parameter bounds will be emitted via the `TypeParameterEmitter`.
    ///
    /// The caller must verify that all parameter bounds are emittable in order to use this mode.
    UseEmitter,
    /// Generic parameter declarations will be copied directly from the class declaration of the
    /// component class.
    ///
    /// The caller must only use the generated TCB code in a context where such copies will still
    /// be valid, such as an inline type check block.
    CopyClassNodes,
    /// Any generic parameters for the component context class will be set to `any`.
    ///
    /// Produces a less useful type, but is always safe to use.
    FallbackToAny,
}

/// A [`ReferenceTarget`] with the converted directive.
#[derive(Clone, Copy, Debug)]
pub enum TcbReferenceTarget<'t, 'a> {
    /// A directive on a node.
    Directive {
        /// The directive.
        directive: &'t TcbDirectiveMetadata<'t>,
        /// The node it is on.
        node: DirectiveOwner<'t, 'a>,
    },
    /// The element or `<ng-template>` that has the reference.
    Node(ElementOrTemplate<'t, 'a>),
}

/// A [`BindingConsumer`] with the converted directive.
#[derive(Clone, Copy, Debug)]
pub enum TcbBindingConsumer<'t, 'a> {
    /// A directive that has an input or output of the name.
    Directive(&'t TcbDirectiveMetadata<'t>),
    /// The element or `<ng-template>` itself.
    Node(ElementOrTemplate<'t, 'a>),
}

/// Overall generation context for the type check block.
///
/// `Context` handles operations during code generation which are global with respect to the whole
/// block. It's responsible for variable name allocation and management of any imports needed. It
/// also contains the template metadata itself.
///
/// In upstream, `boundTarget` returns converted directives. Here the queries that return a
/// directive are methods of the context, because the conversion changes the environment; the other
/// ones are on [`bound_target`](Self::bound_target). The names in a conflicting host directive
/// binding need no conversion: use `bound_target.directive(id).name`.
pub struct Context<'c, 't, 'a> {
    /// The environment that the block is generated into.
    pub env: &'c mut dyn TcbEnvironment<'t>,
    /// The options of `env`.
    pub config: TypeCheckingConfig,
    /// Checks elements and properties.
    pub dom_schema_checker: &'c mut dyn DomSchemaChecker,
    /// Records problems of the template.
    pub oob_recorder: &'c mut dyn OutOfBandDiagnosticRecorder,
    /// The id of the block.
    pub id: TypeCheckId<'t>,
    /// Semantic information about the template or the host bindings.
    pub bound_target: &'t R3BoundTarget<'t, 'a>,
    /// Schemas that apply to the template.
    pub schemas: &'t [SchemaMetadata],
    /// Whether the component is standalone.
    pub host_is_standalone: bool,
    /// Whether the component preserves whitespaces.
    pub host_preserve_whitespaces: bool,
    /// Where the nodes of the template are in its file.
    pub template_offsets: &'t OffsetMap,
    /// Where the nodes of the host element are in the class's file.
    pub host_offsets: &'t OffsetMap,
    pipes: Option<&'t FxHashMap<&'t str, TcbPipeMetadata<'t>>>,
    next_id: u32,
}

impl<'c, 't, 'a> Context<'c, 't, 'a> {
    /// A context for a block.
    pub fn new(
        env: &'c mut dyn TcbEnvironment<'t>,
        dom_schema_checker: &'c mut dyn DomSchemaChecker,
        oob_recorder: &'c mut dyn OutOfBandDiagnosticRecorder,
        meta: &TcbTypeCheckBlockMetadata<'t, 'a>,
    ) -> Self {
        Self {
            config: *env.config(),
            env,
            dom_schema_checker,
            oob_recorder,
            id: meta.id,
            bound_target: meta.bound_target,
            schemas: meta.schemas,
            host_is_standalone: meta.is_standalone,
            host_preserve_whitespaces: meta.preserve_whitespaces,
            template_offsets: meta.template_offsets,
            host_offsets: meta.host_offsets,
            pipes: meta.pipes,
            next_id: 1,
        }
    }

    /// Allocate a new variable name for use within the `Context`.
    ///
    /// Currently this uses a monotonically increasing counter, but in the future the variable name
    /// might change depending on the type of data being stored.
    pub fn allocate_id(&mut self) -> String {
        let id = self.next_id;
        self.next_id += 1;
        format!("_t{id}")
    }

    /// The pipe that a name in the template stands for.
    pub fn get_pipe_by_name(&self, name: &str) -> Option<&'t TcbPipeMetadata<'t>> {
        self.pipes?.get(name)
    }

    /// The directives which matched a node, if any (`boundTarget.getDirectivesOfNode`).
    pub fn get_directives_of_node(
        &mut self,
        node: DirectiveOwner<'t, 'a>,
    ) -> Option<Vec<&'t TcbDirectiveMetadata<'t>>> {
        let ids = self.bound_target.get_directives_of_node(node)?;
        Some(ids.iter().map(|&id| self.env.directive(id)).collect())
    }

    /// What a `#reference` refers to (`boundTarget.getReferenceTarget`).
    pub fn get_reference_target(
        &mut self,
        reference: &'t R3Reference<'a>,
    ) -> Option<TcbReferenceTarget<'t, 'a>> {
        Some(match self.bound_target.get_reference_target(reference)? {
            ReferenceTarget::Directive { directive, node } => {
                TcbReferenceTarget::Directive { directive: self.env.directive(directive), node }
            }
            ReferenceTarget::Node(node) => TcbReferenceTarget::Node(node),
        })
    }

    /// The entity to which a binding is being made (`boundTarget.getConsumerOfBinding`).
    pub fn get_consumer_of_binding(
        &mut self,
        binding: BindingNode<'t, 'a>,
    ) -> Option<TcbBindingConsumer<'t, 'a>> {
        Some(match self.bound_target.get_consumer_of_binding(binding)? {
            BindingConsumer::Directive(id) => TcbBindingConsumer::Directive(self.env.directive(id)),
            BindingConsumer::Node(node) => TcbBindingConsumer::Node(node),
        })
    }
}
