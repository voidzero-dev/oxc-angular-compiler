//! Ported from `@angular/compiler`, `src/render3/view/t2_binder.ts`.
//!
//! What is there: the types of the results, with the queries that only look something up. Still to
//! port: `Scope`, `DirectiveBinder`, `TemplateBinder`, `extractScopedNodeEntities`,
//! `R3TargetBinder.bind`, `getDeferredTriggerTarget` and `findMatchingDirectivesAndPipes`.

use oxc_angular_compiler::AngularExpression;
use oxc_angular_compiler::ast::expression::BindingPipe;
use oxc_angular_compiler::ast::r3::{R3DeferredBlock, R3Element, R3Reference};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::directive_matching::{SelectorMatcher, SelectorlessMatcher};
use crate::nodes::NodeKey;
use crate::t2_api::{
    BindingConsumer, BindingNode, ConflictingHostDirectiveBinding, DirectiveId, DirectiveMeta,
    DirectiveOwner, ElementTrigger, ForeignComponentMeta, MergedDirective, ReferenceTarget,
    ScopedNode, Target, TemplateEntity,
};

/// Object used to match template nodes to directives.
///
/// It holds ids, not metadata, so one matcher and one table of [`DirectiveMeta`] serve all
/// templates of a scope.
#[derive(Debug)]
pub enum DirectiveMatcher {
    /// Matches by selector. The context of a selector is its directive with the host directives
    /// before it.
    Selector(SelectorMatcher<Vec<DirectiveId>>),
    /// Matches the names of a selectorless template. The directive comes before its host
    /// directives.
    Selectorless(SelectorlessMatcher<DirectiveId>),
}

/// Why a target could not be bound. ngtsc reports the text as an error of the compiler.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BindError {
    /// The target has neither a template nor host bindings.
    EmptyTarget,
    /// An element of this name matches both an Angular directive and a foreign component.
    ForeignComponentConflict(String),
}

impl std::fmt::Display for BindError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyTarget => write!(f, "Empty bound targets are not supported"),
            Self::ForeignComponentConflict(name) => write!(
                f,
                "Conflict: Element '{name}' matches both an Angular directive and a foreign component."
            ),
        }
    }
}

impl std::error::Error for BindError {}

/// Processes [`Target`]s with a given set of directives and performs a binding operation, which
/// returns an object similar to TypeScript's `ts.TypeChecker` that contains knowledge about the
/// target.
#[derive(Clone, Copy, Debug)]
pub struct R3TargetBinder<'t> {
    /// The directives in scope, which the ids of the matcher are indices of.
    pub directives: &'t [DirectiveMeta<'t>],
    /// Finds the directives of a node; `None` matches nothing.
    pub directive_matcher: Option<&'t DirectiveMatcher>,
    /// Finds foreign components by the name of an element.
    pub foreign_component_matcher: Option<&'t SelectorlessMatcher<ForeignComponentMeta<'t>>>,
}

impl<'t> R3TargetBinder<'t> {
    /// Perform a binding operation on the given `Target` and return a `BoundTarget` which contains
    /// metadata about the types referenced in the template.
    ///
    /// # Errors
    /// For what upstream throws an error for.
    #[expect(clippy::needless_pass_by_value, clippy::todo, reason = "not ported yet")]
    pub fn bind<'a>(&self, target: Target<'t, 'a>) -> Result<R3BoundTarget<'t, 'a>, BindError> {
        if target.template.is_none() && target.host.is_none() {
            return Err(BindError::EmptyTarget);
        }
        todo!("port R3TargetBinder.bind")
    }
}

/// Result of performing the binding operation against a [`Target`].
///
/// The original `Target` is accessible, as well as a suite of methods for extracting binding
/// information regarding the `Target`.
///
/// The fields have upstream's names. They are public in the crate only: `bind` fills them, and
/// everything else asks the methods. Where upstream returns a new array, `null` or a set, these
/// return a slice of what is stored, empty where there is nothing.
#[derive(Debug)]
pub struct R3BoundTarget<'t, 'a> {
    /// The original `Target` that was bound.
    pub target: Target<'t, 'a>,
    /// The directives given to the binder.
    pub(crate) directive_table: &'t [DirectiveMeta<'t>],
    /// The directives made by merging, whose ids follow those of `directive_table`.
    pub(crate) merged_directives: Vec<MergedDirective<'t>>,
    pub(crate) directives: FxHashMap<NodeKey, Vec<DirectiveId>>,
    /// The values of `directives` in the order they were set, without duplicates.
    pub(crate) used_directives: Vec<DirectiveId>,
    pub(crate) foreign_components: FxHashMap<NodeKey, ForeignComponentMeta<'t>>,
    /// Without duplicates.
    pub(crate) eager_directives: Vec<DirectiveId>,
    pub(crate) missing_directives: FxHashSet<&'t str>,
    pub(crate) bindings: FxHashMap<NodeKey, BindingConsumer<'t, 'a>>,
    pub(crate) references: FxHashMap<NodeKey, ReferenceTarget<'t, 'a>>,
    pub(crate) expr_targets: FxHashMap<NodeKey, TemplateEntity<'t, 'a>>,
    pub(crate) symbols: FxHashMap<NodeKey, ScopedNode<'t, 'a>>,
    pub(crate) nesting_level: FxHashMap<NodeKey, u32>,
    /// By the scoped node; `None` is the root.
    pub(crate) scoped_node_entities: FxHashMap<Option<NodeKey>, Vec<TemplateEntity<'t, 'a>>>,
    pub(crate) used_pipes: Vec<&'t str>,
    pub(crate) eager_pipes: Vec<&'t str>,
    pub(crate) deferred_blocks: Vec<&'t R3DeferredBlock<'a>>,
    /// The blocks around each owner of directives, if there are any. Upstream searches the scopes
    /// of all blocks each time.
    pub(crate) defer_blocks_of_node: FxHashMap<NodeKey, Vec<&'t R3DeferredBlock<'a>>>,
    pub(crate) pipes: FxHashMap<NodeKey, Vec<&'t R3DeferredBlock<'a>>>,
    pub(crate) conflicting_host_directive_bindings:
        FxHashMap<NodeKey, Vec<ConflictingHostDirectiveBinding<'t>>>,
}

fn slice<'m, K: std::hash::Hash + Eq, V>(map: &'m FxHashMap<K, Vec<V>>, key: &K) -> &'m [V] {
    map.get(key).map_or(&[], Vec::as_slice)
}

impl<'t, 'a> R3BoundTarget<'t, 'a> {
    /// The metadata of a directive that this target returned.
    ///
    /// Upstream has no such method, since it returns the metadata itself.
    pub fn directive(&self, id: DirectiveId) -> &DirectiveMeta<'t> {
        let caller = self.directive_table.len();
        self.directive_table
            .get(id.index())
            .unwrap_or_else(|| &self.merged_directives[id.index() - caller].meta)
    }

    /// The ids of all directives: those of the caller's table and then the merged ones.
    pub fn directive_ids(&self) -> impl Iterator<Item = DirectiveId> + use<'t, 'a> {
        let count = self.directive_table.len() + self.merged_directives.len();
        (0..u32::try_from(count).unwrap_or(u32::MAX)).map(DirectiveId)
    }

    /// The directive of the caller's table that has all of a directive but its inputs and
    /// outputs: the directive itself, or the first that was merged into it.
    pub fn base_directive(&self, id: DirectiveId) -> DirectiveId {
        match id.index().checked_sub(self.directive_table.len()) {
            Some(index) => self.merged_directives[index].base,
            None => id,
        }
    }

    /// For a given template node (either an `Element` or a `Template`), get the set of directives
    /// which matched the node, if any.
    pub fn get_directives_of_node(&self, node: DirectiveOwner<'_, '_>) -> Option<&[DirectiveId]> {
        self.directives.get(&node.key()).map(Vec::as_slice)
    }

    /// For a given template node (usually an `Element`), get the foreign component that matched
    /// the node, if any.
    pub fn get_foreign_component(
        &self,
        element: &R3Element<'_>,
    ) -> Option<ForeignComponentMeta<'t>> {
        self.foreign_components.get(&NodeKey::of(element)).copied()
    }

    /// For a given `Reference`, get the reference's target - either an `Element`, a `Template`, or
    /// a directive on a particular node.
    pub fn get_reference_target(
        &self,
        reference: &R3Reference<'_>,
    ) -> Option<ReferenceTarget<'t, 'a>> {
        self.references.get(&NodeKey::of(reference)).copied()
    }

    /// For a given binding, get the entity to which the binding is being made.
    ///
    /// This will either be a directive or the node itself.
    pub fn get_consumer_of_binding(
        &self,
        binding: BindingNode<'_, '_>,
    ) -> Option<BindingConsumer<'t, 'a>> {
        self.bindings.get(&binding.key()).copied()
    }

    /// If the given expression refers to a `Reference`, `Variable` or `@let` within the `Target`,
    /// then return that.
    ///
    /// This is only defined for expressions that read or write to a property of an
    /// `ImplicitReceiver`.
    pub fn get_expression_target(
        &self,
        expression: &AngularExpression<'_>,
    ) -> Option<TemplateEntity<'t, 'a>> {
        self.expr_targets.get(&NodeKey::of_expression(expression)?).copied()
    }

    /// Given a particular `Reference` or `Variable`, get the `ScopedNode` which created it.
    ///
    /// `None` for those of the top level.
    pub fn get_definition_node_of_symbol(
        &self,
        symbol: TemplateEntity<'_, '_>,
    ) -> Option<ScopedNode<'t, 'a>> {
        self.symbols.get(&symbol.key()).copied()
    }

    /// Get the nesting level of a particular `ScopedNode`.
    ///
    /// This starts at 1 for top-level nodes within the `Target` and increases for nodes
    /// nested at deeper levels.
    pub fn get_nesting_level(&self, node: ScopedNode<'_, '_>) -> u32 {
        self.nesting_level.get(&node.key()).copied().unwrap_or_default()
    }

    /// Get all `Reference`s and `Variables` visible within the given `ScopedNode` (or at the top
    /// level, if `None` is passed).
    pub fn get_entities_in_scope(
        &self,
        node: Option<ScopedNode<'_, '_>>,
    ) -> &[TemplateEntity<'t, 'a>] {
        slice(&self.scoped_node_entities, &node.map(ScopedNode::key))
    }

    /// Get a list of all the directives used by the target,
    /// including directives from `@defer` blocks.
    pub fn get_used_directives(&self) -> &[DirectiveId] {
        &self.used_directives
    }

    /// Get a list of eagerly used directives from the target.
    /// Note: this list *excludes* directives from `@defer` blocks.
    pub fn get_eagerly_used_directives(&self) -> &[DirectiveId] {
        &self.eager_directives
    }

    /// Get a list of all the pipes used by the target,
    /// including pipes from `@defer` blocks.
    pub fn get_used_pipes(&self) -> &[&'t str] {
        &self.used_pipes
    }

    /// Get a list of eagerly used pipes from the target.
    /// Note: this list *excludes* pipes from `@defer` blocks.
    pub fn get_eagerly_used_pipes(&self) -> &[&'t str] {
        &self.eager_pipes
    }

    /// Get a list of all `@defer` blocks used by the target.
    pub fn get_defer_blocks(&self) -> &[&'t R3DeferredBlock<'a>] {
        &self.deferred_blocks
    }

    /// Gets the element that a specific deferred block trigger is targeting. Only the triggers of
    /// an [`ElementTrigger`] can have one.
    ///
    /// * `block` - Block that the trigger belongs to.
    /// * `trigger` - Trigger whose target is being looked up.
    #[expect(clippy::todo, unused_variables, reason = "not ported yet")]
    pub fn get_deferred_trigger_target(
        &self,
        block: &'t R3DeferredBlock<'a>,
        trigger: ElementTrigger<'t, 'a>,
    ) -> Option<&'t R3Element<'a>> {
        todo!("port R3BoundTarget.getDeferredTriggerTarget")
    }

    /// Whether a given node is located in a `@defer` block.
    pub fn is_deferred(&self, node: DirectiveOwner<'_, '_>) -> bool {
        !self.get_defer_blocks_of_node(node).is_empty()
    }

    /// Gets the list of `@defer` blocks enclosing a given element, ordered from outermost to
    /// innermost.
    pub fn get_defer_blocks_of_node(
        &self,
        node: DirectiveOwner<'_, '_>,
    ) -> &[&'t R3DeferredBlock<'a>] {
        slice(&self.defer_blocks_of_node, &node.key())
    }

    /// Gets the list of `@defer` blocks enclosing a given pipe, ordered from outermost to
    /// innermost.
    pub fn get_defer_blocks_of_pipe(&self, ast: &BindingPipe<'_>) -> &[&'t R3DeferredBlock<'a>] {
        slice(&self.pipes, &NodeKey::of(ast))
    }

    /// Checks whether a component/directive that was referenced directly in the template exists.
    pub fn referenced_directive_exists(&self, name: &str) -> bool {
        !self.missing_directives.contains(name)
    }

    /// Returns any cases of conflicting host bindings that were detected during directive matching.
    pub fn get_conflicting_host_directive_bindings(
        &self,
        node: DirectiveOwner<'_, '_>,
    ) -> &[ConflictingHostDirectiveBinding<'t>] {
        slice(&self.conflicting_host_directive_bindings, &node.key())
    }
}
