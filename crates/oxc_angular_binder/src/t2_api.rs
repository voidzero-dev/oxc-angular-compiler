//! Ported from `@angular/compiler`, `src/render3/view/t2_api.ts`.
//!
//! Lifetimes: `'a` is the arena of the template's AST; `'t` is the time for which the AST and the
//! metadata of the directives are borrowed. All answers point into them, and none is copied.
//!
//! Upstream passes the metadata objects of the directives around and compares them with `===`.
//! Here a directive is a [`DirectiveId`]: the index of its [`DirectiveMeta`] in the table that the
//! caller gives to the binder. See [`DirectiveMeta`] for what gets an entry of its own.
//!
//! Not ported: `ContentBlock` as a [`ScopedNode`]. The parser of `oxc_angular_compiler` has no node
//! for `@content` yet. The interfaces `TargetBinder` and `BoundTarget` have one implementation
//! each, so they are the structs of [`t2_binder`](crate::t2_binder) and not traits.

use oxc_angular_compiler::ast::r3::{
    R3BoundAttribute, R3BoundEvent, R3BoundaryBlock, R3BoundaryErrorBlock, R3Component, R3Content,
    R3DeferredBlock, R3DeferredBlockError, R3DeferredBlockLoading, R3DeferredBlockPlaceholder,
    R3Directive, R3Element, R3ForLoopBlock, R3ForLoopBlockEmpty, R3HostElement,
    R3HoverDeferredTrigger, R3IfBlockBranch, R3InteractionDeferredTrigger, R3LetDeclaration,
    R3Node, R3Reference, R3SwitchBlockCaseGroup, R3Template, R3TextAttribute, R3Variable,
    R3ViewportDeferredTrigger,
};
use oxc_span::Span;

use crate::nodes::NodeKey;
use crate::property_mapping::{Binding, ClassPropertyMapping};

/// A directive, as the index of its [`DirectiveMeta`].
///
/// Ids below the length of the caller's table are the caller's. The binder gives the ids from
/// there on to directives it merges; see [`MergedDirective`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DirectiveId(pub u32);

impl DirectiveId {
    /// The id as an index.
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// Declares an enum of references to nodes, with the parts that all node unions have.
macro_rules! node_union {
    ($(#[$doc:meta])* $name:ident { $($(#[$variant_doc:meta])* $variant:ident($node:ident),)* }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug)]
        pub enum $name<'t, 'a> {
            $($(#[$variant_doc])* $variant(&'t $node<'a>),)*
        }

        impl $name<'_, '_> {
            /// The identity of the node.
            pub fn key(self) -> NodeKey {
                match self {
                    $(Self::$variant(node) => NodeKey::of(node),)*
                }
            }

            /// The source span of the node.
            pub fn source_span(self) -> Span {
                match self {
                    $(Self::$variant(node) => node.source_span,)*
                }
            }
        }

        /// Two are equal if they are the same node, like upstream's objects.
        impl PartialEq for $name<'_, '_> {
            fn eq(&self, other: &Self) -> bool {
                self.key() == other.key()
            }
        }

        impl Eq for $name<'_, '_> {}

        $(impl<'t, 'a> From<&'t $node<'a>> for $name<'t, 'a> {
            fn from(node: &'t $node<'a>) -> Self {
                Self::$variant(node)
            }
        })*
    };
}

node_union! {
    /// Node that has a `Scope` associated with it.
    ScopedNode {
        /// An `<ng-template>` or a structural directive.
        Template(R3Template),
        /// The `@case`s of a `@switch` that share their contents.
        SwitchBlockCaseGroup(R3SwitchBlockCaseGroup),
        /// An `@if`, `@else if` or `@else`.
        IfBlockBranch(R3IfBlockBranch),
        /// A `@for`.
        ForLoopBlock(R3ForLoopBlock),
        /// The `@empty` of a `@for`.
        ForLoopBlockEmpty(R3ForLoopBlockEmpty),
        /// A `@defer`.
        DeferredBlock(R3DeferredBlock),
        /// The `@error` of a `@defer`.
        DeferredBlockError(R3DeferredBlockError),
        /// The `@loading` of a `@defer`.
        DeferredBlockLoading(R3DeferredBlockLoading),
        /// The `@placeholder` of a `@defer`.
        DeferredBlockPlaceholder(R3DeferredBlockPlaceholder),
        /// A `@boundary`. Upstream's type leaves it out, but its binder has a scope for it.
        BoundaryBlock(R3BoundaryBlock),
        /// The `@error` of a `@boundary`. Like `BoundaryBlock`.
        BoundaryErrorBlock(R3BoundaryErrorBlock),
        /// An `<ng-content>`.
        Content(R3Content),
        /// The host element of a directive, for its host bindings.
        HostElement(R3HostElement),
    }
}

node_union! {
    /// Entity that is local to the template and defined within the template.
    TemplateEntity {
        /// A `#name`.
        Reference(R3Reference),
        /// A `let-name`, a `let` of a structural directive or a variable of a block.
        Variable(R3Variable),
        /// A `@let`.
        LetDeclaration(R3LetDeclaration),
    }
}

impl<'t> TemplateEntity<'t, '_> {
    /// The name that the entity declares.
    pub fn name(self) -> &'t str {
        match self {
            Self::Reference(node) => node.name.as_str(),
            Self::Variable(node) => node.name.as_str(),
            Self::LetDeclaration(node) => node.name.as_str(),
        }
    }
}

node_union! {
    /// Nodes that can have directives applied to them.
    DirectiveOwner {
        /// An element.
        Element(R3Element),
        /// An `<ng-template>` or a structural directive.
        Template(R3Template),
        /// The element of a component in selectorless syntax.
        Component(R3Component),
        /// A `@Directive` in selectorless syntax.
        Directive(R3Directive),
        /// The host element of a directive, for its host bindings.
        HostElement(R3HostElement),
    }
}

node_union! {
    /// The nodes that directives are matched on by selector (`Element | Template`).
    ElementOrTemplate {
        /// An element.
        Element(R3Element),
        /// An `<ng-template>` or a structural directive.
        Template(R3Template),
    }
}

impl<'t, 'a> From<ElementOrTemplate<'t, 'a>> for DirectiveOwner<'t, 'a> {
    fn from(node: ElementOrTemplate<'t, 'a>) -> Self {
        match node {
            ElementOrTemplate::Element(node) => Self::Element(node),
            ElementOrTemplate::Template(node) => Self::Template(node),
        }
    }
}

node_union! {
    /// A node that can bind to an input or output (`BoundAttribute | BoundEvent | TextAttribute`).
    BindingNode {
        /// `[name]="value"`, `name="{{value}}"` or `*name="value"`.
        BoundAttribute(R3BoundAttribute),
        /// `(name)="value"`.
        BoundEvent(R3BoundEvent),
        /// `name="value"`.
        TextAttribute(R3TextAttribute),
    }
}

node_union! {
    /// The triggers of a `@defer` that can refer to an element
    /// (`HoverDeferredTrigger | InteractionDeferredTrigger | ViewportDeferredTrigger`).
    ElementTrigger {
        /// `on hover(ref)`.
        Hover(R3HoverDeferredTrigger),
        /// `on interaction(ref)`.
        Interaction(R3InteractionDeferredTrigger),
        /// `on viewport(ref)`.
        Viewport(R3ViewportDeferredTrigger),
    }
}

impl<'t> ElementTrigger<'t, '_> {
    /// The name of the reference to the element, unless the trigger is implicit.
    pub fn reference(self) -> Option<&'t str> {
        match self {
            Self::Hover(node) => node.reference.as_deref(),
            Self::Interaction(node) => node.reference.as_deref(),
            Self::Viewport(node) => node.reference.as_deref(),
        }
    }
}

/// Possible values that a reference can be resolved to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReferenceTarget<'t, 'a> {
    /// A directive on a node.
    Directive {
        /// The directive.
        directive: DirectiveId,
        /// The node it is on, which is never a host element.
        node: DirectiveOwner<'t, 'a>,
    },
    /// The element or `<ng-template>` that has the reference.
    Node(ElementOrTemplate<'t, 'a>),
}

/// The entity to which a binding is being made (`DirectiveT | Element | Template`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindingConsumer<'t, 'a> {
    /// A directive that has an input or output of the name.
    Directive(DirectiveId),
    /// The element or `<ng-template>` itself.
    Node(ElementOrTemplate<'t, 'a>),
}

/// The type of a binding to a host directive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BindingKind {
    /// An input.
    Input,
    /// An output.
    Output,
}

/// Information about a host directive binding that was exposed under conflicting aliases.
#[derive(Clone, Debug)]
pub struct ConflictingHostDirectiveBinding<'t> {
    /// The directive that the binding belongs to.
    pub directive: DirectiveId,
    /// Name of the class member that the binding would write into.
    pub class_property_name: &'t str,
    /// Aliases that caused the conflict, each once, in the order they were found.
    pub conflicting_aliases: Vec<&'t str>,
    /// Type of the binding.
    pub kind: BindingKind,
}

/// A logical target for analysis, which could contain a template or other types of bindings.
#[derive(Clone, Debug, Default)]
pub struct Target<'t, 'a> {
    /// The nodes of the template.
    pub template: Option<&'t [R3Node<'a>]>,
    /// The host bindings.
    pub host: Option<HostTarget<'t, 'a>>,
}

/// The host bindings of a [`Target`].
#[derive(Clone, Debug)]
pub struct HostTarget<'t, 'a> {
    /// The node made from the host bindings.
    pub node: &'t R3HostElement<'a>,
    /// The directives on the host element: the class itself and its host directives.
    pub directives: Vec<DirectiveId>,
}

/// A data structure which captures the animation trigger names that are statically resolvable
/// and whether some names could not be statically evaluated.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LegacyAnimationTriggerNames<'t> {
    /// Whether some names could not be statically evaluated.
    pub includes_dynamic_animations: bool,
    /// The names that could.
    pub static_trigger_names: Vec<&'t str>,
}

/// Metadata regarding a directive that's needed to match it against template elements. This is
/// provided by a consumer of the t2 APIs.
///
/// The caller gives the binder a table of these. **An entry stands for one of upstream's metadata
/// objects**, and those are not one per class: a directive that several directives of the scope
/// have as host directive has an object for each of them, with the inputs and outputs that this
/// use exposes and [`MatchSource::HostDirective`]. `HostDirectivesResolver` makes them, and they
/// are matched together: the group of a selector is `[...host directives, the directive]`, in the
/// order of upstream's `SelectorMatcher.addSelectables` calls.
///
/// [`ref_key`](Self::ref_key) is what tells whether two entries are the same class.
#[derive(Clone, Debug)]
pub struct DirectiveMeta<'t> {
    /// Name of the directive class (used for debugging).
    pub name: &'t str,
    /// Key that uniquely identifies the reference to the directive's class (`ref.key`).
    pub ref_key: &'t str,
    /// The selector for the directive or `None` if there isn't one.
    pub selector: Option<&'t str>,
    /// Whether the directive is a component.
    pub is_component: bool,
    /// The inputs which this directive claims.
    pub inputs: ClassPropertyMapping<Binding<'t>>,
    /// The outputs which this directive claims.
    pub outputs: ClassPropertyMapping<Binding<'t>>,
    /// Name under which the directive is exported, if any (`exportAs` in Angular).
    pub export_as: Option<Vec<&'t str>>,
    /// Whether the directive is a structural directive (e.g. `<div *ngIf></div>`).
    pub is_structural: bool,
    /// If the directive is a component, includes the selectors of its `ng-content` elements.
    pub ng_content_selectors: Option<Vec<&'t str>>,
    /// Whether the template of the component preserves whitespaces.
    pub preserve_whitespaces: bool,
    /// The name of legacy animations that the user defines in the component.
    pub animation_trigger_names: Option<LegacyAnimationTriggerNames<'t>>,
    /// Tracks how the directive was matched.
    pub match_source: MatchSource,
}

/// The metadata that `dedupeAndMergeDirectives` makes when a host directive applies to a node in
/// more than one way: it has the inputs and outputs of all of them.
#[derive(Clone, Debug)]
pub struct MergedDirective<'t> {
    /// The first of the merged directives. Everything but the inputs and outputs is its.
    pub base: DirectiveId,
    /// The merged metadata.
    pub meta: DirectiveMeta<'t>,
}

/// Metadata regarding a foreign component that's needed to match it against template elements.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ForeignComponentMeta<'t> {
    /// Name of the foreign component (used for matching and debugging).
    pub name: &'t str,
}

/// Possible ways that a directive can be matched.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MatchSource {
    /// The directive was matched by its selector.
    #[default]
    Selector,
    /// The directive was applied as a host directive.
    HostDirective,
}
