//! Ported from `@angular/compiler`, `src/render3/view/t2_binder.ts`.
//!
//! Upstream's structure is kept: `Scopes` finds the names of each view, `DirectiveBinder` the
//! directives of each node, and `TemplateBinder` what the expressions refer to. Two things are
//! stored in another way:
//!
//! - upstream gives each scope a map of all the names it can see. Here one map has the names by
//!   scope, and a lookup goes through the scopes around;
//! - upstream searches the scopes of all `@defer` blocks for a node each time it is asked for its
//!   blocks. Here each scope knows the blocks around it.
//!
//! Not ported: `findMatchingDirectivesAndPipes`, a function for tools outside of Angular's
//! repository, which nothing in ngtsc calls.

use std::collections::hash_map::Entry;

use oxc_angular_compiler::AngularExpression;
use oxc_angular_compiler::ast::expression::BindingPipe;
use oxc_angular_compiler::ast::r3::{
    R3BoundAttribute, R3BoundEvent, R3Component, R3DeferredBlock, R3Directive, R3Element,
    R3IcuPlaceholder, R3Node, R3Reference, R3SwitchBlockCaseGroup, R3Template, R3TemplateAttr,
    R3TextAttribute, R3Variable,
};
use oxc_angular_compiler::is_js_whitespace;
use oxc_span::Span;
use oxc_str::Ident;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::changes::{Change, Changes};
use crate::directive_matching::{
    NodeSelector, SelectorMatcher, SelectorlessMatcher, is_ng_template,
};
use crate::nodes::NodeKey;
use crate::property_mapping::{Binding, ClassPropertyMapping};
use crate::t2_api::{
    BindingConsumer, BindingKind, BindingNode, ConflictingHostDirectiveBinding, DirectiveId,
    DirectiveMeta, DirectiveOwner, ElementOrTemplate, ElementTrigger, ForeignComponentMeta,
    MatchSource, MergedDirective, ReferenceTarget, ScopedNode, Target, TemplateEntity,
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
    /// An element or attribute has this name, which starts with a colon and has no second one:
    /// `[:foo]`. `splitNsName` throws for it.
    UnsupportedName(String),
}

impl std::fmt::Display for BindError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyTarget => write!(f, "Empty bound targets are not supported"),
            Self::ForeignComponentConflict(name) => write!(
                f,
                "Conflict: Element '{name}' matches both an Angular directive and a foreign component."
            ),
            Self::UnsupportedName(name) => {
                write!(f, "Unsupported format \"{name}\" expecting \":namespace:name\"")
            }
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
    /// What the version of Angular has.
    pub changes: Changes,
}

impl<'t> R3TargetBinder<'t> {
    /// Perform a binding operation on the given `Target` and return a `BoundTarget` which contains
    /// metadata about the types referenced in the template.
    ///
    /// # Errors
    /// For what upstream throws an error for.
    pub fn bind<'a>(&self, target: Target<'t, 'a>) -> Result<R3BoundTarget<'t, 'a>, BindError> {
        if target.template.is_none() && target.host.is_none() {
            return Err(BindError::EmptyTarget);
        }
        let template = target.template.unwrap_or_default();

        // First, parse the template into a `Scope` structure. This operation captures the syntactic
        // scopes in the template and makes them available for later use.
        let scopes = Scopes::apply(template);

        // Next, perform directive matching on the template using the `DirectiveBinder`. This finds:
        //   - directives: Map of nodes (elements & ng-templates) to the directives on them.
        //   - bindings: Map of inputs, outputs, and attributes to the directive/element that claims
        //     them.
        //   - references: Map of #references to their targets.
        let mut matched = DirectiveBinder::apply(template, self)?;

        // Finally, run the TemplateBinder to bind references, variables, and other entities within
        // the template. This extracts all the metadata that doesn't depend on directive matching.
        let names = TemplateBinder::apply_with_scope(template, &scopes);

        // Upstream also runs the `TemplateBinder` on the host element. It does not look at the
        // bindings, and there is nothing else to find: the nesting level is 0.
        if let Some(host) = &target.host {
            matched.used_directives.extend(&host.directives);
            matched.directives.insert(NodeKey::of(host.node), host.directives.clone());
        }

        let count = self.directives.len() + matched.merged_directives.len();
        Ok(R3BoundTarget {
            target,
            directive_table: self.directives,
            merged_directives: matched.merged_directives,
            directives: matched.directives,
            used_directives: unique(matched.used_directives, count),
            foreign_components: matched.foreign_components,
            eager_directives: unique(matched.eager_directives, count),
            missing_directives: matched.missing_directives,
            bindings: matched.bindings,
            references: matched.references,
            conflicting_host_directive_bindings: matched.conflicting_host_directive_bindings,
            expr_targets: names.expressions,
            symbols: names.symbols,
            used_pipes: names.used_pipes,
            eager_pipes: names.eager_pipes,
            pipes: names.pipes,
            deferred_blocks: names.deferred_blocks,
            scopes,
        })
    }
}

/// Keeps the first of each id. There are `count` ids.
fn unique(mut ids: Vec<DirectiveId>, count: usize) -> Vec<DirectiveId> {
    let mut is_known = vec![false; count];
    ids.retain(|id| !std::mem::replace(&mut is_known[id.index()], true));
    ids
}

/// A scope, as an index of [`Scopes::all`]. The scopes around one have smaller ids.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ScopeId(u32);

impl ScopeId {
    const ROOT: Self = Self(0);
}

/// The `@defer` blocks around a scope, as an index of [`Scopes::defer_blocks`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DeferBlocksId(u32);

impl DeferBlocksId {
    const NONE: Self = Self(0);
}

/// Represents a binding scope within a template.
#[derive(Clone, Copy, Debug)]
struct Scope<'t, 'a> {
    /// `None` for the scope of the whole template, like `root_node`.
    parent: Option<ScopeId>,
    root_node: Option<ScopedNode<'t, 'a>>,
    /// The number of scopes around it. Upstream computes this in the `TemplateBinder`.
    nesting_level: u32,
    /// What `getEnclosingDeferBlocks` returns. The scope is deferred if there are any.
    defer_blocks: DeferBlocksId,
}

/// All scopes of a template (`Scope`, with the maps that upstream's objects have).
///
/// Any variables, references, or other named entities declared within the template will be captured
/// and available by name in `named_entities`.
#[derive(Debug)]
struct Scopes<'t, 'a> {
    /// In the order of the template, starting with that of the whole template.
    all: Vec<Scope<'t, 'a>>,
    /// The scopes of the nodes that have one (`childScopes`).
    by_node: FxHashMap<NodeKey, ScopeId>,
    /// Named members of each scope, such as `Reference`s or `Variable`s.
    named_entities: FxHashMap<(ScopeId, Ident<'a>), TemplateEntity<'t, 'a>>,
    /// The same in the order they were declared.
    declarations: Vec<(ScopeId, TemplateEntity<'t, 'a>)>,
    /// The first has no blocks, and no other.
    defer_blocks: Vec<Vec<&'t R3DeferredBlock<'a>>>,
    /// The element-like nodes in scopes that are deferred (`elementLikeInScope`).
    defer_blocks_of_nodes: FxHashMap<NodeKey, DeferBlocksId>,
}

/// The variables that a node declares in its own scope.
fn variables<'t, 'a>(
    node: ScopedNode<'t, 'a>,
) -> impl Iterator<Item = &'t R3Variable<'a>> + use<'t, 'a> {
    let (first, rest): (Option<&R3Variable<'_>>, &[R3Variable<'_>]) = match node {
        ScopedNode::Template(node) => (None, &node.variables),
        ScopedNode::IfBlockBranch(node) => (node.expression_alias.as_ref(), &[]),
        ScopedNode::ForLoopBlock(node) => (Some(&node.item), &node.context_variables),
        ScopedNode::BoundaryErrorBlock(node) => (None, &node.context_variables),
        ScopedNode::SwitchBlockCaseGroup(_)
        | ScopedNode::ForLoopBlockEmpty(_)
        | ScopedNode::DeferredBlock(_)
        | ScopedNode::DeferredBlockError(_)
        | ScopedNode::DeferredBlockLoading(_)
        | ScopedNode::DeferredBlockPlaceholder(_)
        | ScopedNode::BoundaryBlock(_)
        | ScopedNode::Content(_)
        // Upstream does not declare the variables of a `@content` either.
        | ScopedNode::ContentBlock(_)
        | ScopedNode::HostElement(_) => (None, &[]),
    };
    first.into_iter().chain(rest)
}

/// The nodes in the scope of a node.
fn children<'t, 'a>(node: ScopedNode<'t, 'a>) -> &'t [R3Node<'a>] {
    match node {
        ScopedNode::Template(node) => &node.children,
        ScopedNode::SwitchBlockCaseGroup(node) => &node.children,
        ScopedNode::IfBlockBranch(node) => &node.children,
        ScopedNode::ForLoopBlock(node) => &node.children,
        ScopedNode::ForLoopBlockEmpty(node) => &node.children,
        ScopedNode::DeferredBlock(node) => &node.children,
        ScopedNode::DeferredBlockError(node) => &node.children,
        ScopedNode::DeferredBlockLoading(node) => &node.children,
        ScopedNode::DeferredBlockPlaceholder(node) => &node.children,
        ScopedNode::BoundaryBlock(node) => &node.children,
        ScopedNode::BoundaryErrorBlock(node) => &node.children,
        ScopedNode::Content(node) => &node.children,
        ScopedNode::ContentBlock(node) => &node.children,
        ScopedNode::HostElement(_) => &[],
    }
}

impl<'t, 'a> Scopes<'t, 'a> {
    /// Process a template and construct its scopes.
    fn apply(template: &'t [R3Node<'a>]) -> Self {
        let mut scopes = Self {
            all: vec![Scope {
                parent: None,
                root_node: None,
                nesting_level: 0,
                defer_blocks: DeferBlocksId::NONE,
            }],
            by_node: FxHashMap::default(),
            named_entities: FxHashMap::default(),
            declarations: Vec::new(),
            defer_blocks: vec![Vec::new()],
            defer_blocks_of_nodes: FxHashMap::default(),
        };
        scopes.visit_all(ScopeId::ROOT, template);
        scopes
    }

    fn get(&self, scope: ScopeId) -> &Scope<'t, 'a> {
        &self.all[scope.0 as usize]
    }

    /// The scope of a node, or that of the whole template. `None` for a node that is not in the
    /// template.
    fn of_node(&self, node: Option<ScopedNode<'_, '_>>) -> Option<ScopeId> {
        node.map_or(Some(ScopeId::ROOT), |node| self.by_node.get(&node.key()).copied())
    }

    fn ingest_scoped_node(&mut self, parent: ScopeId, node: impl Into<ScopedNode<'t, 'a>>) {
        let node = node.into();
        let Scope { nesting_level, mut defer_blocks, .. } = *self.get(parent);
        if let ScopedNode::DeferredBlock(block) = node {
            let outer = self.defer_blocks[defer_blocks.0 as usize].iter().copied();
            let blocks = outer.chain([block]).collect();
            defer_blocks = DeferBlocksId(id(self.defer_blocks.len()));
            self.defer_blocks.push(blocks);
        }
        let scope = ScopeId(id(self.all.len()));
        self.all.push(Scope {
            parent: Some(parent),
            root_node: Some(node),
            nesting_level: nesting_level + 1,
            defer_blocks,
        });
        self.by_node.insert(node.key(), scope);

        for variable in variables(node) {
            self.maybe_declare(scope, variable.name, variable);
        }
        self.visit_all(scope, children(node));
    }

    fn visit_all(&mut self, scope: ScopeId, nodes: &'t [R3Node<'a>]) {
        for node in nodes {
            self.visit(scope, node);
        }
    }

    fn visit(&mut self, scope: ScopeId, node: &'t R3Node<'a>) {
        match node {
            R3Node::Element(node) => {
                self.visit_element_like(scope, &node.directives, &node.references, &node.children);
                self.add_element_like(scope, &**node);
            }
            R3Node::Component(node) => {
                self.visit_element_like(scope, &node.directives, &node.references, &node.children);
                self.add_element_like(scope, &**node);
            }
            R3Node::Template(node) => {
                self.add_element_like(scope, &**node);
                // References on a <ng-template> are defined in the outer scope, so capture them
                // before processing the template's child scope.
                self.visit_element_like(scope, &node.directives, &node.references, &[]);
                // Next, create an inner scope and process the template within it.
                self.ingest_scoped_node(scope, &**node);
            }
            R3Node::Directive(node) => self.visit_directive(scope, node),
            R3Node::Variable(node) => self.maybe_declare(scope, node.name, &**node),
            R3Node::Reference(node) => self.maybe_declare(scope, node.name, &**node),
            R3Node::LetDeclaration(node) => self.maybe_declare(scope, node.name, &**node),
            R3Node::Content(node) => self.ingest_scoped_node(scope, &**node),
            R3Node::ContentBlock(node) => self.ingest_scoped_node(scope, &**node),
            R3Node::DeferredBlock(node) => {
                self.ingest_scoped_node(scope, &**node);
                if let Some(placeholder) = &node.placeholder {
                    self.ingest_scoped_node(scope, placeholder);
                }
                if let Some(loading) = &node.loading {
                    self.ingest_scoped_node(scope, loading);
                }
                if let Some(error) = &node.error {
                    self.ingest_scoped_node(scope, error);
                }
            }
            R3Node::DeferredBlockPlaceholder(node) => self.ingest_scoped_node(scope, &**node),
            R3Node::DeferredBlockLoading(node) => self.ingest_scoped_node(scope, &**node),
            R3Node::DeferredBlockError(node) => self.ingest_scoped_node(scope, &**node),
            R3Node::BoundaryBlock(node) => {
                self.ingest_scoped_node(scope, &**node);
                for block in &node.error_blocks {
                    self.ingest_scoped_node(scope, block);
                }
            }
            R3Node::BoundaryErrorBlock(node) => self.ingest_scoped_node(scope, &**node),
            R3Node::SwitchBlock(node) => {
                for group in &node.groups {
                    self.ingest_scoped_node(scope, group);
                }
            }
            R3Node::SwitchBlockCaseGroup(node) => self.ingest_scoped_node(scope, &**node),
            R3Node::ForLoopBlock(node) => {
                self.ingest_scoped_node(scope, &**node);
                if let Some(empty) = &node.empty {
                    self.ingest_scoped_node(scope, empty);
                }
            }
            R3Node::ForLoopBlockEmpty(node) => self.ingest_scoped_node(scope, &**node),
            R3Node::IfBlock(node) => {
                for branch in &node.branches {
                    self.ingest_scoped_node(scope, branch);
                }
            }
            R3Node::IfBlockBranch(node) => self.ingest_scoped_node(scope, &**node),
            R3Node::Comment(_)
            | R3Node::Text(_)
            | R3Node::BoundText(_)
            | R3Node::Icu(_)
            | R3Node::UnknownBlock(_)
            | R3Node::HostElement(_) => {}
        }
    }

    fn visit_element_like(
        &mut self,
        scope: ScopeId,
        directives: &'t [R3Directive<'a>],
        references: &'t [R3Reference<'a>],
        children: &'t [R3Node<'a>],
    ) {
        for directive in directives {
            self.visit_directive(scope, directive);
        }
        for reference in references {
            self.maybe_declare(scope, reference.name, reference);
        }
        self.visit_all(scope, children);
    }

    fn visit_directive(&mut self, scope: ScopeId, directive: &'t R3Directive<'a>) {
        self.add_element_like(scope, directive);
        for reference in &directive.references {
            self.maybe_declare(scope, reference.name, reference);
        }
    }

    fn add_element_like(&mut self, scope: ScopeId, node: impl Into<DirectiveOwner<'t, 'a>>) {
        let defer_blocks = self.get(scope).defer_blocks;
        if defer_blocks != DeferBlocksId::NONE {
            self.defer_blocks_of_nodes.insert(node.into().key(), defer_blocks);
        }
    }

    /// Declare something with a name, as long as that name isn't taken.
    fn maybe_declare(
        &mut self,
        scope: ScopeId,
        name: Ident<'a>,
        thing: impl Into<TemplateEntity<'t, 'a>>,
    ) {
        if let Entry::Vacant(entry) = self.named_entities.entry((scope, name)) {
            let thing = thing.into();
            entry.insert(thing);
            self.declarations.push((scope, thing));
        }
    }

    /// Look up a variable within a scope and those around it.
    fn lookup(&self, scope: ScopeId, name: Ident<'_>) -> Option<TemplateEntity<'t, 'a>> {
        if self.named_entities.is_empty() {
            return None;
        }
        let mut scope = Some(scope);
        while let Some(id) = scope {
            if let Some(entity) = self.named_entities.get(&(id, name)) {
                return Some(*entity);
            }
            scope = self.get(id).parent;
        }
        None
    }

    /// Everything that `lookup` finds from a scope (`extractScopedNodeEntities`), starting with the
    /// names of the outermost scope. A name that is declared again keeps its place.
    fn entities_in_scope(&self, scope: ScopeId) -> Vec<TemplateEntity<'t, 'a>> {
        let mut scopes = Vec::new();
        let mut current = Some(scope);
        while let Some(id) = current {
            scopes.push(id);
            current = self.get(id).parent;
        }
        let mut entities = Vec::new();
        let mut places = FxHashMap::default();
        for scope in scopes.into_iter().rev() {
            for (_, entity) in self.declarations.iter().filter(|(owner, _)| *owner == scope) {
                match places.entry(entity.name()) {
                    Entry::Occupied(place) => entities[*place.get()] = *entity,
                    Entry::Vacant(place) => {
                        place.insert(entities.len());
                        entities.push(*entity);
                    }
                }
            }
        }
        entities
    }

    fn defer_blocks(&self, id: Option<&DeferBlocksId>) -> &[&'t R3DeferredBlock<'a>] {
        &self.defer_blocks[id.map_or(0, |id| id.0 as usize)]
    }
}

/// An index as the scopes store it. Each has a node behind it, whose span is made of `u32`s.
fn id(length: usize) -> u32 {
    u32::try_from(length).expect("more scopes than bytes in the template")
}

/// Processes a template and matches directives on nodes (elements and templates).
#[derive(Debug)]
struct DirectiveBinder<'t, 'a> {
    directive_table: &'t [DirectiveMeta<'t>],
    directive_matcher: Option<&'t DirectiveMatcher>,
    foreign_matcher: Option<&'t SelectorlessMatcher<ForeignComponentMeta<'t>>>,
    changes: Changes,
    /// Indicates whether we are visiting elements within a `defer` block.
    is_in_defer_block: bool,
    /// The first error. Upstream stops there; here the result is not used.
    error: Option<BindError>,
    /// The selector of the current node, kept for its memory.
    css_selector: NodeSelector<'t>,

    merged_directives: Vec<MergedDirective<'t>>,
    directives: FxHashMap<NodeKey, Vec<DirectiveId>>,
    /// The values of `directives` in the order they were set.
    used_directives: Vec<DirectiveId>,
    foreign_components: FxHashMap<NodeKey, ForeignComponentMeta<'t>>,
    eager_directives: Vec<DirectiveId>,
    missing_directives: FxHashSet<&'t str>,
    bindings: FxHashMap<NodeKey, BindingConsumer<'t, 'a>>,
    references: FxHashMap<NodeKey, ReferenceTarget<'t, 'a>>,
    conflicting_host_directive_bindings:
        FxHashMap<NodeKey, Vec<ConflictingHostDirectiveBinding<'t>>>,
}

/// Selects the inputs or the outputs of a directive.
fn mapping<'m, 't>(
    directive: &'m DirectiveMeta<'t>,
    kind: BindingKind,
) -> &'m ClassPropertyMapping<Binding<'t>> {
    match kind {
        BindingKind::Input => &directive.inputs,
        BindingKind::Output => &directive.outputs,
    }
}

impl<'t, 'a> DirectiveBinder<'t, 'a> {
    /// Process a template (list of `Node`s) and perform directive matching against each node.
    fn apply(template: &'t [R3Node<'a>], target: &R3TargetBinder<'t>) -> Result<Self, BindError> {
        let mut binder = Self {
            directive_table: target.directives,
            directive_matcher: target.directive_matcher,
            foreign_matcher: target.foreign_component_matcher,
            changes: target.changes,
            is_in_defer_block: false,
            error: None,
            css_selector: NodeSelector::default(),
            merged_directives: Vec::new(),
            directives: FxHashMap::default(),
            used_directives: Vec::new(),
            foreign_components: FxHashMap::default(),
            eager_directives: Vec::new(),
            missing_directives: FxHashSet::default(),
            bindings: FxHashMap::default(),
            references: FxHashMap::default(),
            conflicting_host_directive_bindings: FxHashMap::default(),
        };
        binder.visit_all(template);
        match binder.error.take() {
            Some(error) => Err(error),
            None => Ok(binder),
        }
    }

    fn visit_all(&mut self, nodes: &'t [R3Node<'a>]) {
        for node in nodes {
            self.visit(node);
        }
    }

    fn visit(&mut self, node: &'t R3Node<'a>) {
        match node {
            R3Node::Element(node) => {
                let node = &**node;
                self.visit_element_or_template(
                    node.into(),
                    (&node.attributes, &node.inputs, &node.outputs),
                    &[],
                    &node.references,
                );
                self.visit_directives(&node.directives);
                self.visit_all(&node.children);
            }
            R3Node::Template(node) => {
                let node = &**node;
                self.visit_element_or_template(
                    node.into(),
                    (&node.attributes, &node.inputs, &node.outputs),
                    &node.template_attrs,
                    &node.references,
                );
                self.visit_directives(&node.directives);
                self.visit_all(&node.children);
                if let Some(attributes) = wrapped_attributes(node) {
                    self.copy_bindings(node, attributes);
                }
            }
            R3Node::Component(node) => self.visit_component(node),
            R3Node::Directive(node) => self.visit_directives(std::slice::from_ref(&**node)),
            R3Node::DeferredBlock(node) => {
                let was_in_defer_block = std::mem::replace(&mut self.is_in_defer_block, true);
                self.visit_all(&node.children);
                self.is_in_defer_block = was_in_defer_block;

                if let Some(placeholder) = &node.placeholder {
                    self.visit_all(&placeholder.children);
                }
                if let Some(loading) = &node.loading {
                    self.visit_all(&loading.children);
                }
                if let Some(error) = &node.error {
                    self.visit_all(&error.children);
                }
            }
            R3Node::DeferredBlockPlaceholder(node) => self.visit_all(&node.children),
            R3Node::DeferredBlockLoading(node) => self.visit_all(&node.children),
            R3Node::DeferredBlockError(node) => self.visit_all(&node.children),
            R3Node::BoundaryBlock(node) => {
                self.visit_all(&node.children);
                for block in &node.error_blocks {
                    self.visit_all(&block.children);
                }
            }
            R3Node::BoundaryErrorBlock(node) => self.visit_all(&node.children),
            R3Node::SwitchBlock(node) => {
                for group in &node.groups {
                    self.visit_all(&group.children);
                }
            }
            R3Node::SwitchBlockCaseGroup(node) => self.visit_all(&node.children),
            R3Node::ForLoopBlock(node) => {
                self.visit_all(&node.children);
                if let Some(empty) = &node.empty {
                    self.visit_all(&empty.children);
                }
            }
            R3Node::ForLoopBlockEmpty(node) => self.visit_all(&node.children),
            R3Node::IfBlock(node) => {
                for branch in &node.branches {
                    self.visit_all(&branch.children);
                }
            }
            R3Node::IfBlockBranch(node) => self.visit_all(&node.children),
            R3Node::Content(node) => self.visit_all(&node.children),
            R3Node::ContentBlock(node) => self.visit_all(&node.children),
            // `DirectiveBinder` does not visit expressions.
            R3Node::Comment(_)
            | R3Node::Text(_)
            | R3Node::BoundText(_)
            | R3Node::Variable(_)
            | R3Node::Reference(_)
            | R3Node::Icu(_)
            | R3Node::UnknownBlock(_)
            | R3Node::LetDeclaration(_)
            | R3Node::HostElement(_) => {}
        }
    }

    fn visit_component(&mut self, node: &'t R3Component<'a>) {
        self.track_selectorless_matches_and_directives(
            node.into(),
            node.component_name.as_str(),
            (&node.attributes, &node.inputs, &node.outputs),
            &node.references,
        );
        self.visit_directives(&node.directives);
        self.visit_all(&node.children);
    }

    fn visit_directives(&mut self, nodes: &'t [R3Directive<'a>]) {
        for node in nodes {
            self.track_selectorless_matches_and_directives(
                node.into(),
                node.name.as_str(),
                (&node.attributes, &node.inputs, &node.outputs),
                &node.references,
            );
        }
    }

    fn visit_element_or_template(
        &mut self,
        node: ElementOrTemplate<'t, 'a>,
        attributes: Attributes<'t, 'a>,
        template_attrs: &'t [R3TemplateAttr<'a>],
        references: &'t [R3Reference<'a>],
    ) {
        let mut matched_directives = Vec::new();

        if let Some(DirectiveMatcher::Selector(matcher)) = self.directive_matcher {
            if let Some(name) = self.css_selector.assign(node, self.changes) {
                self.fail(BindError::UnsupportedName(name.to_string()));
            }
            matcher.match_selector(&self.css_selector, |_, results| {
                matched_directives.extend(results);
            });
            self.track_selector_based_bindings_and_directives(
                node,
                &matched_directives,
                attributes,
                template_attrs,
                references,
            );
        } else {
            for reference in references {
                if is_blank(&reference.value) {
                    self.references.insert(NodeKey::of(reference), ReferenceTarget::Node(node));
                }
            }
        }

        if let Some(matcher) = self.foreign_matcher
            && let ElementOrTemplate::Element(element) = node
            // We assume at most one foreign component matches by name.
            && let Some(component) = matcher.match_name(&element.name).first()
        {
            if !matched_directives.is_empty() {
                self.fail(BindError::ForeignComponentConflict(element.name.to_string()));
            }
            self.foreign_components.insert(NodeKey::of(element), *component);
        }
    }

    /// Gives the attributes of a template the consumers of those they are copies of.
    fn copy_bindings(
        &mut self,
        template: &'t R3Template<'a>,
        (attributes, inputs, outputs): Attributes<'t, 'a>,
    ) {
        let mut copy = |copy: BindingNode<'t, 'a>, original: BindingNode<'t, 'a>| {
            if let Some(consumer) = self.bindings.get(&original.key()) {
                self.bindings.insert(copy.key(), *consumer);
            }
        };
        for (to, from) in originals(&template.attributes, attributes, |node| node.source_span) {
            copy(to.into(), from.into());
        }
        for (to, from) in originals(&template.inputs, inputs, |node| node.source_span) {
            copy(to.into(), from.into());
        }
        for (to, from) in originals(&template.outputs, outputs, |node| node.source_span) {
            copy(to.into(), from.into());
        }
    }

    fn fail(&mut self, error: BindError) {
        self.error.get_or_insert(error);
    }

    fn track_matched_directives(
        &mut self,
        node: DirectiveOwner<'t, 'a>,
        matched_directives: &[DirectiveId],
    ) {
        if matched_directives.is_empty() {
            return;
        }
        let directives = if self.changes.has(Change::ConflictingHostDirectiveBindings) {
            self.dedupe_and_merge_directives(node, matched_directives)
        } else {
            matched_directives.to_vec()
        };
        self.used_directives.extend(&directives);
        if !self.is_in_defer_block {
            self.eager_directives.extend(&directives);
        }
        self.directives.insert(node.key(), directives);
    }

    fn dedupe_and_merge_directives(
        &mut self,
        node: DirectiveOwner<'t, 'a>,
        matches: &[DirectiveId],
    ) -> Vec<DirectiveId> {
        let table = self.directive_table;
        let meta = |id: &DirectiveId| &table[id.index()];
        let is_selector_match = |id: &DirectiveId| meta(id).match_source == MatchSource::Selector;
        if matches.iter().all(is_selector_match) {
            return matches.to_vec();
        }

        let mut result = Vec::with_capacity(matches.len());
        // The keys of the host directives that are done.
        let mut host_directives: Vec<&str> = Vec::new();
        for (index, directive) in matches.iter().enumerate() {
            if is_selector_match(directive) {
                result.push(*directive);
                continue;
            }
            let key = meta(directive).ref_key;
            let has_key = |id: &&DirectiveId| meta(id).ref_key == key;
            // Filter out host directives that also matched through the template.
            if host_directives.contains(&key)
                || matches.iter().filter(has_key).any(is_selector_match)
            {
                continue;
            }
            host_directives.push(key);
            let mut others = matches[index + 1..].iter().filter(has_key).peekable();
            if others.peek().is_none() {
                result.push(*directive);
                continue;
            }

            // Merge the bindings for all duplicate host directives.
            let mut inputs = Vec::new();
            let mut outputs = Vec::new();
            for id in std::iter::once(directive).chain(others) {
                self.merge_mapping(node, *id, BindingKind::Input, &mut inputs);
                self.merge_mapping(node, *id, BindingKind::Output, &mut outputs);
            }
            let merged = DirectiveId(id(table.len() + self.merged_directives.len()));
            self.merged_directives.push(MergedDirective {
                base: *directive,
                meta: DirectiveMeta {
                    inputs: ClassPropertyMapping::new(inputs),
                    outputs: ClassPropertyMapping::new(outputs),
                    ..meta(directive).clone()
                },
            });
            result.push(merged);
        }
        result
    }

    fn merge_mapping(
        &mut self,
        node: DirectiveOwner<'t, 'a>,
        directive: DirectiveId,
        kind: BindingKind,
        accumulator: &mut Vec<Binding<'t>>,
    ) {
        let table = self.directive_table;
        let meta = &table[directive.index()];
        for binding in mapping(meta, kind) {
            let class_property_name = binding.class_property_name;
            let mut known = accumulator.iter();
            let Some(existing) =
                known.find(|known| known.class_property_name == class_property_name)
            else {
                // Untracked binding, track it.
                accumulator.push(*binding);
                continue;
            };

            // If the binding is already tracked, but is equivalent to the existing binding, we can
            // keep it.
            if existing == binding {
                continue;
            }

            // Otherwise track the binding as conflicting so it can be reported later.
            let conflicts = self.conflicting_host_directive_bindings.entry(node.key()).or_default();
            let conflict = conflicts.iter_mut().find(|current| {
                table[current.directive.index()].ref_key == meta.ref_key
                    && current.kind == kind
                    && current.class_property_name == class_property_name
            });
            if let Some(ConflictingHostDirectiveBinding { conflicting_aliases, .. }) = conflict {
                if !conflicting_aliases.contains(&binding.binding_property_name) {
                    conflicting_aliases.push(binding.binding_property_name);
                }
                continue;
            }
            let mut conflicting_aliases = vec![existing.binding_property_name];
            // They have the same name if only one of them is a signal.
            if existing.binding_property_name != binding.binding_property_name {
                conflicting_aliases.push(binding.binding_property_name);
            }
            conflicts.push(ConflictingHostDirectiveBinding {
                directive,
                class_property_name,
                conflicting_aliases,
                kind,
            });
        }
    }

    fn track_selectorless_matches_and_directives(
        &mut self,
        node: DirectiveOwner<'t, 'a>,
        name: &'t str,
        (attributes, inputs, outputs): Attributes<'t, 'a>,
        references: &'t [R3Reference<'a>],
    ) {
        let Some(DirectiveMatcher::Selectorless(matcher)) = self.directive_matcher else {
            return;
        };
        let directives = matcher.match_name(name);
        let Some(&first) = directives.first() else {
            self.missing_directives.insert(name);
            return;
        };

        self.track_matched_directives(node, directives);

        let table = self.directive_table;
        // The last directive that has the name gets the binding.
        let mut set_binding = |attribute: BindingNode<'t, 'a>, name: &str, kind: BindingKind| {
            let mut claiming = directives.iter().rev();
            if let Some(directive) = claiming
                .find(|id| mapping(&table[id.index()], kind).has_binding_property_name(name))
            {
                self.bindings.insert(attribute.key(), BindingConsumer::Directive(*directive));
            }
        };
        for input in inputs {
            set_binding(input.into(), &input.name, BindingKind::Input);
        }
        for attribute in attributes {
            set_binding(attribute.into(), &attribute.name, BindingKind::Input);
        }
        for output in outputs {
            set_binding(output.into(), &output.name, BindingKind::Output);
        }

        // Upstream: it's unclear how references should behave under selectorless, given that
        // there's one named class which can bring in multiple host directives. For the time being
        // only register the first directive as the reference target.
        for reference in references {
            let target = ReferenceTarget::Directive { directive: first, node };
            self.references.insert(NodeKey::of(reference), target);
        }
    }

    fn track_selector_based_bindings_and_directives(
        &mut self,
        node: ElementOrTemplate<'t, 'a>,
        directives: &[DirectiveId],
        (attributes, inputs, outputs): Attributes<'t, 'a>,
        template_attrs: &'t [R3TemplateAttr<'a>],
        references: &'t [R3Reference<'a>],
    ) {
        self.track_matched_directives(node.into(), directives);

        let table = self.directive_table;
        let find = |is_wanted: &dyn Fn(&DirectiveMeta<'t>) -> bool| {
            directives.iter().copied().find(|id| is_wanted(&table[id.index()]))
        };

        // Resolve any references that are created on this node.
        for reference in references {
            // If the reference expression is empty, then it matches the "primary" directive on the
            // node (if there is one). Otherwise it matches the host node itself (either an element
            // or <ng-template> node).
            let value = reference.value.as_str();
            let directive = if is_blank(value) {
                // This could be a reference to a component if there is one.
                find(&|directive| directive.is_component)
            } else {
                // This should be a reference to a directive exported via exportAs.
                let directive = find(&|directive| {
                    directive.export_as.as_ref().is_some_and(|names| names.contains(&value))
                });
                if directive.is_none() {
                    // No matching directive was found - this reference points to an unknown target.
                    // Leave it unmapped.
                    continue;
                }
                directive
            };
            let target = match directive {
                // This reference points to a directive.
                Some(directive) => ReferenceTarget::Directive { directive, node: node.into() },
                // This reference points to the node itself.
                None => ReferenceTarget::Node(node),
            };
            self.references.insert(NodeKey::of(reference), target);
        }

        // Associate attributes/bindings on the node with directives or with the node itself.
        let mut set_attribute_binding =
            |attribute: BindingNode<'t, 'a>, name: &str, kind: BindingKind| {
                let directive =
                    find(&|directive| mapping(directive, kind).has_binding_property_name(name));
                let consumer =
                    directive.map_or(BindingConsumer::Node(node), BindingConsumer::Directive);
                self.bindings.insert(attribute.key(), consumer);
            };

        // Node inputs (bound attributes) and text attributes can be bound to an input on a
        // directive.
        for input in inputs {
            set_attribute_binding(input.into(), &input.name, BindingKind::Input);
        }
        for attribute in attributes {
            set_attribute_binding(attribute.into(), &attribute.name, BindingKind::Input);
        }
        for attribute in template_attrs {
            match attribute {
                R3TemplateAttr::Bound(attribute) => {
                    set_attribute_binding(attribute.into(), &attribute.name, BindingKind::Input);
                }
                R3TemplateAttr::Text(attribute) => {
                    set_attribute_binding(attribute.into(), &attribute.name, BindingKind::Input);
                }
            }
        }
        // Node outputs (bound events) can be bound to an output on a directive.
        for output in outputs {
            set_attribute_binding(output.into(), &output.name, BindingKind::Output);
        }
    }
}

/// The attributes, inputs and outputs of a node.
type Attributes<'t, 'a> =
    (&'t [R3TextAttribute<'a>], &'t [R3BoundAttribute<'a>], &'t [R3BoundEvent<'a>]);

/// The attributes of the node that a structural directive is on, if `template` is for one.
///
/// `wrapInTemplate` gives the template most attributes, inputs and outputs of the node, for content
/// projection. In upstream these are the same objects, so what is found for those of the node,
/// which are visited later, also holds for those of the template. The parser of
/// `oxc_angular_compiler` makes copies.
fn wrapped_attributes<'t, 'a>(template: &'t R3Template<'a>) -> Option<Attributes<'t, 'a>> {
    if template.tag_name.is_some_and(|name| is_ng_template(name.as_str())) {
        return None;
    }
    match template.children.first()? {
        R3Node::Element(node) => Some((&node.attributes, &node.inputs, &node.outputs)),
        R3Node::Component(node) => Some((&node.attributes, &node.inputs, &node.outputs)),
        _ => None,
    }
}

/// Pairs `copies` with the nodes of `originals` they were made from. The others of `originals` are
/// not in `copies`, and the order is the same.
fn originals<'t, T>(
    copies: &'t [T],
    originals: &'t [T],
    span: impl Fn(&T) -> Span,
) -> impl Iterator<Item = (&'t T, &'t T)> {
    let mut originals = originals.iter();
    copies.iter().filter_map(move |copy| {
        originals.find(|original| span(original) == span(copy)).map(|original| (copy, original))
    })
}

/// `value.trim() === ''`
fn is_blank(value: &str) -> bool {
    value.chars().all(is_js_whitespace)
}

/// Processes a template and extract metadata about expressions and symbols within.
///
/// This is a companion to the `DirectiveBinder` that doesn't require knowledge of directives matched
/// within the template in order to operate.
#[derive(Debug)]
struct TemplateBinder<'s, 't, 'a> {
    scopes: &'s Scopes<'t, 'a>,
    /// The scope of the node that is being visited, whose `root_node` is upstream's `rootNode`.
    scope: ScopeId,
    /// The expressions that are still to be visited, the next one last.
    stack: Vec<&'t AngularExpression<'a>>,

    /// Which entities the expressions refer to (`bindings`).
    expressions: FxHashMap<NodeKey, TemplateEntity<'t, 'a>>,
    /// Where the entities of nested scopes are declared.
    symbols: FxHashMap<NodeKey, ScopeId>,
    used_pipes: Vec<&'t str>,
    eager_pipes: Vec<&'t str>,
    /// The blocks around each pipe that has any.
    pipes: FxHashMap<NodeKey, DeferBlocksId>,
    deferred_blocks: Vec<&'t R3DeferredBlock<'a>>,
}

impl<'s, 't, 'a> TemplateBinder<'s, 't, 'a> {
    /// Process a template and extract metadata about expressions and symbols within.
    fn apply_with_scope(template: &'t [R3Node<'a>], scopes: &'s Scopes<'t, 'a>) -> Self {
        let mut binder = Self {
            scopes,
            scope: ScopeId::ROOT,
            stack: Vec::new(),
            expressions: FxHashMap::default(),
            symbols: FxHashMap::default(),
            used_pipes: Vec::new(),
            eager_pipes: Vec::new(),
            pipes: FxHashMap::default(),
            deferred_blocks: Vec::new(),
        };
        binder.visit_all(template);
        binder
    }

    fn scope_of(&self, node: impl Into<ScopedNode<'t, 'a>>) -> ScopeId {
        self.scopes.by_node[&node.into().key()]
    }

    /// `ingestScopedNode` and `ingest`.
    fn ingest_scoped_node(&mut self, node: impl Into<ScopedNode<'t, 'a>>) {
        let node = node.into();
        let child_scope = self.scope_of(node);
        let scope = std::mem::replace(&mut self.scope, child_scope);

        // For <ng-template>s, process only variables and child nodes. Inputs, outputs,
        // templateAttrs, and references were all processed in the scope of the containing template.
        for variable in variables(node) {
            self.visit_entity(variable);
        }
        match node {
            ScopedNode::ForLoopBlock(node) => {
                self.visit_optional_expression(
                    node.track_by.as_ref().map(|track_by| &track_by.ast),
                );
            }
            ScopedNode::DeferredBlock(node) => self.deferred_blocks.push(node),
            ScopedNode::BoundaryErrorBlock(node) => {
                self.visit_optional_expression(node.expression.as_ref());
            }
            _ => {}
        }
        self.visit_all(children(node));

        self.scope = scope;
    }

    fn visit_all(&mut self, nodes: &'t [R3Node<'a>]) {
        for node in nodes {
            self.visit(node);
        }
    }

    fn visit(&mut self, node: &'t R3Node<'a>) {
        match node {
            R3Node::BoundText(node) => self.visit_expression(&node.value),
            R3Node::Element(node) => {
                self.visit_bindings(&node.inputs, &node.outputs);
                self.visit_directives(&node.directives);
                self.visit_references(&node.references);
                self.visit_all(&node.children);
            }
            R3Node::Component(node) => {
                self.visit_bindings(&node.inputs, &node.outputs);
                self.visit_directives(&node.directives);
                self.visit_references(&node.references);
                self.visit_all(&node.children);
            }
            R3Node::Directive(node) => self.visit_directives(std::slice::from_ref(&**node)),
            R3Node::Template(node) => {
                // First, visit inputs, outputs and template attributes of the template node. The
                // expressions that are copies refer to what the originals refer to.
                let scope = self.scope;
                if wrapped_attributes(node).is_some() {
                    self.scope = self.scope_of(&**node);
                }
                self.visit_bindings(&node.inputs, &node.outputs);
                self.scope = scope;
                self.visit_directives(&node.directives);
                for attribute in &node.template_attrs {
                    if let R3TemplateAttr::Bound(attribute) = attribute {
                        self.visit_expression(&attribute.value);
                    }
                }
                self.visit_references(&node.references);
                // Next, recurse into the template.
                self.ingest_scoped_node(&**node);
            }
            R3Node::Variable(node) => self.visit_entity(&**node),
            R3Node::Reference(node) => self.visit_entity(&**node),
            R3Node::LetDeclaration(node) => {
                self.visit_expression(&node.value);
                self.visit_entity(&**node);
            }
            R3Node::Content(node) => self.ingest_scoped_node(&**node),
            R3Node::ContentBlock(node) => self.ingest_scoped_node(&**node),
            R3Node::Icu(node) => {
                for (_, text) in &node.vars {
                    self.visit_expression(&text.value);
                }
                for (_, placeholder) in &node.placeholders {
                    if let R3IcuPlaceholder::BoundText(text) = placeholder {
                        self.visit_expression(&text.value);
                    }
                }
            }
            R3Node::DeferredBlock(node) => {
                self.ingest_scoped_node(&**node);
                for triggers in [&node.triggers, &node.prefetch_triggers, &node.hydrate_triggers] {
                    self.visit_optional_expression(triggers.when.as_ref().map(|when| &when.value));
                }
                if let Some(placeholder) = &node.placeholder {
                    self.ingest_scoped_node(placeholder);
                }
                if let Some(loading) = &node.loading {
                    self.ingest_scoped_node(loading);
                }
                if let Some(error) = &node.error {
                    self.ingest_scoped_node(error);
                }
            }
            R3Node::DeferredBlockPlaceholder(node) => self.ingest_scoped_node(&**node),
            R3Node::DeferredBlockLoading(node) => self.ingest_scoped_node(&**node),
            R3Node::DeferredBlockError(node) => self.ingest_scoped_node(&**node),
            R3Node::BoundaryBlock(node) => {
                self.ingest_scoped_node(&**node);
                for block in &node.error_blocks {
                    self.ingest_scoped_node(block);
                }
            }
            R3Node::BoundaryErrorBlock(node) => self.ingest_scoped_node(&**node),
            R3Node::SwitchBlock(node) => {
                self.visit_expression(&node.expression);
                for group in &node.groups {
                    self.visit_switch_block_case_group(group);
                }
                if let Some(check) = &node.exhaustive_check {
                    self.visit_optional_expression(check.expression.as_ref());
                }
            }
            R3Node::SwitchBlockCaseGroup(node) => self.visit_switch_block_case_group(node),
            R3Node::ForLoopBlock(node) => {
                self.visit_expression(&node.expression.ast);
                self.ingest_scoped_node(&**node);
                if let Some(empty) = &node.empty {
                    self.ingest_scoped_node(empty);
                }
            }
            R3Node::ForLoopBlockEmpty(node) => self.ingest_scoped_node(&**node),
            R3Node::IfBlock(node) => {
                for branch in &node.branches {
                    self.visit_optional_expression(branch.expression.as_ref());
                    self.ingest_scoped_node(branch);
                }
            }
            R3Node::IfBlockBranch(node) => {
                self.visit_optional_expression(node.expression.as_ref());
                self.ingest_scoped_node(&**node);
            }
            R3Node::Comment(_)
            | R3Node::Text(_)
            | R3Node::UnknownBlock(_)
            | R3Node::HostElement(_) => {}
        }
    }

    fn visit_switch_block_case_group(&mut self, group: &'t R3SwitchBlockCaseGroup<'a>) {
        for case in &group.cases {
            self.visit_optional_expression(case.expression.as_ref());
        }
        self.ingest_scoped_node(group);
    }

    fn visit_bindings(
        &mut self,
        inputs: &'t [R3BoundAttribute<'a>],
        outputs: &'t [R3BoundEvent<'a>],
    ) {
        for input in inputs {
            self.visit_expression(&input.value);
        }
        for output in outputs {
            self.visit_expression(&output.handler);
        }
    }

    fn visit_directives(&mut self, directives: &'t [R3Directive<'a>]) {
        for directive in directives {
            self.visit_bindings(&directive.inputs, &directive.outputs);
            self.visit_references(&directive.references);
        }
    }

    fn visit_references(&mut self, references: &'t [R3Reference<'a>]) {
        for reference in references {
            self.visit_entity(reference);
        }
    }

    /// Register a variable, reference or `@let` as a symbol in the current view.
    fn visit_entity(&mut self, entity: impl Into<TemplateEntity<'t, 'a>>) {
        if self.scope != ScopeId::ROOT {
            self.symbols.insert(entity.into().key(), self.scope);
        }
    }

    fn visit_optional_expression(&mut self, ast: Option<&'t AngularExpression<'a>>) {
        if let Some(ast) = ast {
            self.visit_expression(ast);
        }
    }

    /// Visits an expression and all in it, in the order of upstream's `RecursiveAstVisitor`: a
    /// node, and then its children from left to right.
    fn visit_expression(&mut self, ast: &'t AngularExpression<'a>) {
        self.stack.push(ast);
        while let Some(ast) = self.stack.pop() {
            let end = self.stack.len();
            match ast {
                AngularExpression::Empty(_)
                | AngularExpression::ImplicitReceiver(_)
                | AngularExpression::ThisReceiver(_)
                | AngularExpression::LiteralPrimitive(_)
                | AngularExpression::RegularExpressionLiteral(_) => {}
                AngularExpression::BindingPipe(ast) => {
                    self.visit_pipe(ast);
                    self.stack.push(&ast.exp);
                    self.stack.extend(&ast.args);
                }
                // These types of AST expressions can refer to expression roots, which could be
                // variables or references in the current scope.
                AngularExpression::PropertyRead(ast) => {
                    self.maybe_map(NodeKey::of(&**ast), &ast.receiver, ast.name);
                    self.stack.push(&ast.receiver);
                }
                AngularExpression::SafePropertyRead(ast) => {
                    self.maybe_map(NodeKey::of(&**ast), &ast.receiver, ast.name);
                    self.stack.push(&ast.receiver);
                }
                AngularExpression::Chain(ast) => self.stack.extend(&ast.expressions),
                AngularExpression::Conditional(ast) => {
                    self.stack.extend([&ast.condition, &ast.true_exp, &ast.false_exp]);
                }
                AngularExpression::KeyedRead(ast) => self.stack.extend([&ast.receiver, &ast.key]),
                AngularExpression::SafeKeyedRead(ast) => {
                    self.stack.extend([&ast.receiver, &ast.key]);
                }
                AngularExpression::LiteralArray(ast) => self.stack.extend(&ast.expressions),
                AngularExpression::LiteralMap(ast) => self.stack.extend(&ast.values),
                AngularExpression::Interpolation(ast) => self.stack.extend(&ast.expressions),
                AngularExpression::Binary(ast) => self.stack.extend([&ast.left, &ast.right]),
                AngularExpression::Unary(ast) => self.stack.push(&ast.expr),
                AngularExpression::PrefixNot(ast) => self.stack.push(&ast.expression),
                AngularExpression::TypeofExpression(ast) => self.stack.push(&ast.expression),
                AngularExpression::VoidExpression(ast) => self.stack.push(&ast.expression),
                AngularExpression::NonNullAssert(ast) => self.stack.push(&ast.expression),
                AngularExpression::Call(ast) => {
                    self.stack.push(&ast.receiver);
                    self.stack.extend(&ast.args);
                }
                AngularExpression::SafeCall(ast) => {
                    self.stack.push(&ast.receiver);
                    self.stack.extend(&ast.args);
                }
                AngularExpression::TaggedTemplateLiteral(ast) => {
                    self.stack.push(&ast.tag);
                    self.stack.extend(&ast.template.expressions);
                }
                AngularExpression::TemplateLiteral(ast) => self.stack.extend(&ast.expressions),
                AngularExpression::ParenthesizedExpression(ast) => self.stack.push(&ast.expression),
                AngularExpression::SpreadElement(ast) => self.stack.push(&ast.expression),
                AngularExpression::ArrowFunction(ast) => self.stack.push(&ast.body),
            }
            self.stack[end..].reverse();
        }
    }

    fn visit_pipe(&mut self, ast: &'t BindingPipe<'a>) {
        let name = ast.name.as_str();
        let defer_blocks = self.scopes.get(self.scope).defer_blocks;
        if !self.used_pipes.contains(&name) {
            self.used_pipes.push(name);
        }
        if defer_blocks != DeferBlocksId::NONE {
            self.pipes.insert(NodeKey::of(ast), defer_blocks);
        } else if !self.eager_pipes.contains(&name) {
            self.eager_pipes.push(name);
        }
    }

    fn maybe_map(&mut self, ast: NodeKey, receiver: &AngularExpression<'a>, name: Ident<'a>) {
        // If the receiver of the expression isn't the `ImplicitReceiver`, this isn't the root of an
        // `AST` expression that maps to a `Variable` or `Reference`.
        if !matches!(receiver, AngularExpression::ImplicitReceiver(_)) {
            return;
        }

        // Check whether the name exists in the current scope. If so, map it. Otherwise, the name is
        // probably a property on the top-level component context.
        if let Some(target) = self.scopes.lookup(self.scope, name) {
            self.expressions.insert(ast, target);
        }
    }
}

/// Result of performing the binding operation against a [`Target`].
///
/// The original `Target` is accessible, as well as a suite of methods for extracting binding
/// information regarding the `Target`.
///
/// The fields have upstream's names. Where upstream returns a new array, `null` or a set, the
/// methods return a slice of what is stored, empty where there is nothing.
#[derive(Debug)]
pub struct R3BoundTarget<'t, 'a> {
    /// The original `Target` that was bound.
    pub target: Target<'t, 'a>,
    /// The directives given to the binder.
    directive_table: &'t [DirectiveMeta<'t>],
    /// The directives made by merging, whose ids follow those of `directive_table`.
    merged_directives: Vec<MergedDirective<'t>>,
    directives: FxHashMap<NodeKey, Vec<DirectiveId>>,
    /// The values of `directives` in the order they were set, each once.
    used_directives: Vec<DirectiveId>,
    foreign_components: FxHashMap<NodeKey, ForeignComponentMeta<'t>>,
    /// Each once.
    eager_directives: Vec<DirectiveId>,
    missing_directives: FxHashSet<&'t str>,
    bindings: FxHashMap<NodeKey, BindingConsumer<'t, 'a>>,
    references: FxHashMap<NodeKey, ReferenceTarget<'t, 'a>>,
    conflicting_host_directive_bindings:
        FxHashMap<NodeKey, Vec<ConflictingHostDirectiveBinding<'t>>>,
    expr_targets: FxHashMap<NodeKey, TemplateEntity<'t, 'a>>,
    symbols: FxHashMap<NodeKey, ScopeId>,
    used_pipes: Vec<&'t str>,
    eager_pipes: Vec<&'t str>,
    pipes: FxHashMap<NodeKey, DeferBlocksId>,
    deferred_blocks: Vec<&'t R3DeferredBlock<'a>>,
    /// `nestingLevel`, `scopedNodeEntities` and `deferredScopes`.
    scopes: Scopes<'t, 'a>,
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
        self.scopes.get(*self.symbols.get(&symbol.key())?).root_node
    }

    /// Get the nesting level of a particular `ScopedNode`.
    ///
    /// This starts at 1 for top-level nodes within the `Target` and increases for nodes
    /// nested at deeper levels.
    pub fn get_nesting_level(&self, node: ScopedNode<'_, '_>) -> u32 {
        self.scopes.of_node(Some(node)).map_or(0, |scope| self.scopes.get(scope).nesting_level)
    }

    /// Get all `Reference`s and `Variables` visible within the given `ScopedNode` (or at the top
    /// level, if `None` is passed).
    ///
    /// This is computed for each call, since only a language service asks for it.
    pub fn get_entities_in_scope(
        &self,
        node: Option<ScopedNode<'_, '_>>,
    ) -> Vec<TemplateEntity<'t, 'a>> {
        let scope = self.scopes.of_node(node);
        scope.map_or_else(Vec::new, |scope| self.scopes.entities_in_scope(scope))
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
    pub fn get_deferred_trigger_target(
        &self,
        block: &'t R3DeferredBlock<'a>,
        trigger: ElementTrigger<'t, 'a>,
    ) -> Option<&'t R3Element<'a>> {
        let Some(name) = trigger.reference() else {
            let mut target = None;
            // Skip over comment nodes. Currently by default the template parser doesn't capture
            // comments, but we have a safeguard here just in case since it can be enabled.
            let children = block.placeholder.as_ref()?.children.iter();
            for child in children.filter(|child| !matches!(child, R3Node::Comment(_))) {
                // We can only infer the trigger if there's one root element node. Any other nodes
                // at the root make it so that we can't infer the trigger anymore.
                if target.is_some() {
                    return None;
                }
                if let R3Node::Element(element) = child {
                    target = Some(&**element);
                }
            }
            return target;
        };

        let outside_ref = self.find_entity_in_scope(block.into(), name);

        // First try to resolve the target in the scope of the main deferred block. Note that we
        // skip triggers defined inside the main block itself, because they might not exist yet.
        if let Some(TemplateEntity::Reference(reference)) = outside_ref
            && self.get_definition_node_of_symbol(reference.into()) != Some(block.into())
            && let Some(target) = self.get_reference_target(reference)
        {
            return reference_target_to_element(target);
        }

        // If the trigger couldn't be found in the main block, check the placeholder block which is
        // shown before the main block has loaded.
        let placeholder = block.placeholder.as_ref()?;
        match self.find_entity_in_scope(placeholder.into(), name)? {
            TemplateEntity::Reference(reference) => {
                reference_target_to_element(self.get_reference_target(reference)?)
            }
            TemplateEntity::Variable(_) | TemplateEntity::LetDeclaration(_) => None,
        }
    }

    /// Finds an entity with a specific name in a scope.
    ///
    /// * `root_node` - Root node of the scope.
    /// * `name` - Name of the entity.
    fn find_entity_in_scope(
        &self,
        root_node: ScopedNode<'t, 'a>,
        name: &str,
    ) -> Option<TemplateEntity<'t, 'a>> {
        self.scopes.lookup(self.scopes.of_node(Some(root_node))?, Ident::from(name))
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
        self.scopes.defer_blocks(self.scopes.defer_blocks_of_nodes.get(&node.key()))
    }

    /// Gets the list of `@defer` blocks enclosing a given pipe, ordered from outermost to
    /// innermost.
    pub fn get_defer_blocks_of_pipe(&self, ast: &BindingPipe<'_>) -> &[&'t R3DeferredBlock<'a>] {
        self.scopes.defer_blocks(self.pipes.get(&NodeKey::of(ast)))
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
        self.conflicting_host_directive_bindings.get(&node.key()).map_or(&[], Vec::as_slice)
    }
}

/// Coerces a `ReferenceTarget` to an `Element`, if possible.
fn reference_target_to_element<'t, 'a>(
    target: ReferenceTarget<'t, 'a>,
) -> Option<&'t R3Element<'a>> {
    match target {
        ReferenceTarget::Node(ElementOrTemplate::Element(element))
        | ReferenceTarget::Directive { node: DirectiveOwner::Element(element), .. } => {
            Some(element)
        }
        _ => None,
    }
}
