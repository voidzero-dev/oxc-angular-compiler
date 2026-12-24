//! The identity of an AST node, for maps from nodes.
//!
//! Upstream keys its maps by the node object. Here a node is identified by its address and its
//! type. Of the three ways to identify a node this is the only one that needs no change to the
//! AST and no pass over it:
//!
//! - an id in each node would grow every node for the emitter, which never asks for one, and
//!   every place that makes a node would have to take part;
//! - an index from a walk needs either that id field or a map from the address, and then the
//!   address will do.
//!
//! **Why it is sound.** A [`NodeKey`] is only a number: it is never turned back into a pointer,
//! so no use of one can touch memory. It is *right* as long as the nodes stay where they are.
//! They do: keys are made from `&'t` references into the tree, and whoever keeps keys keeps such
//! references too ([`BoundTarget`] has the lifetime `'t`). While the tree is borrowed nothing in
//! it can be moved, replaced or freed, and an arena never moves what it holds.
//!
//! **Why the type is part of it.** The first field of a struct can have the address of the
//! struct, and the arena AST has many nodes in place: the loop variable of a `R3ForLoopBlock`,
//! the `@placeholder` of a `R3DeferredBlock`. Two nodes of *one* type never share an address,
//! since a type cannot hold itself in place and no node type has the size zero.
//!
//! An expression is identified by the struct in the box, such as [`PropertyRead`], and not by the
//! `AngularExpression` that holds the box: the enum is a handle which can be moved while the box
//! stays. [`NodeKey::of_expression`] does this.
//!
//! [`BoundTarget`]: crate::t2_binder::R3BoundTarget

use oxc_angular_compiler::AngularExpression;
use oxc_angular_compiler::ast::expression::{BindingPipe, PropertyRead, SafePropertyRead};
use oxc_angular_compiler::ast::r3::{
    R3BoundAttribute, R3BoundEvent, R3BoundaryBlock, R3BoundaryErrorBlock, R3Component, R3Content,
    R3ContentBlock, R3DeferredBlock, R3DeferredBlockError, R3DeferredBlockLoading,
    R3DeferredBlockPlaceholder, R3Directive, R3Element, R3ForLoopBlock, R3ForLoopBlockEmpty,
    R3HostElement, R3HoverDeferredTrigger, R3IfBlockBranch, R3InteractionDeferredTrigger,
    R3LetDeclaration, R3Reference, R3SwitchBlockCaseGroup, R3Template, R3TextAttribute, R3Variable,
    R3ViewportDeferredTrigger,
};

/// Identifies a node of a template's tree or of one of its expressions.
///
/// See the [module](self) for what makes this right.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeKey {
    address: usize,
    kind: NodeKind,
}

impl std::fmt::Debug for NodeKey {
    /// The address differs between runs, so nothing should be printed in its order.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}@{:x}", self.kind, self.address)
    }
}

impl NodeKey {
    /// The key of `node`, which must be a reference into the tree and not to a node on its way
    /// into one.
    pub fn of<T: AstNode>(node: &T) -> Self {
        const { assert!(size_of::<T>() > 0) }
        Self { address: std::ptr::from_ref(node).addr(), kind: T::KIND }
    }

    /// The key of an expression that the binder can say something about: the ones that can name a
    /// template entity, and pipes.
    pub fn of_expression(expression: &AngularExpression<'_>) -> Option<Self> {
        match expression {
            AngularExpression::PropertyRead(ast) => Some(Self::of(&**ast)),
            AngularExpression::SafePropertyRead(ast) => Some(Self::of(&**ast)),
            AngularExpression::BindingPipe(ast) => Some(Self::of(&**ast)),
            _ => None,
        }
    }
}

/// A type whose nodes have a [`NodeKey`]. To give another type one, add it to the list below.
pub trait AstNode {
    /// The tag that keeps a node apart from a node of another type at the same address.
    const KIND: NodeKind;
}

macro_rules! node_kinds {
    ($($kind:ident($node:ty),)*) => {
        /// The types of the nodes that have a [`NodeKey`].
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum NodeKind {
            $(#[doc = concat!("A `", stringify!($node), "`.")] $kind,)*
        }

        $(impl AstNode for $node {
            const KIND: NodeKind = NodeKind::$kind;
        })*
    };
}

node_kinds! {
    BindingPipe(BindingPipe<'_>),
    BoundAttribute(R3BoundAttribute<'_>),
    BoundEvent(R3BoundEvent<'_>),
    BoundaryBlock(R3BoundaryBlock<'_>),
    BoundaryErrorBlock(R3BoundaryErrorBlock<'_>),
    Component(R3Component<'_>),
    Content(R3Content<'_>),
    ContentBlock(R3ContentBlock<'_>),
    DeferredBlock(R3DeferredBlock<'_>),
    DeferredBlockError(R3DeferredBlockError<'_>),
    DeferredBlockLoading(R3DeferredBlockLoading<'_>),
    DeferredBlockPlaceholder(R3DeferredBlockPlaceholder<'_>),
    Directive(R3Directive<'_>),
    Element(R3Element<'_>),
    ForLoopBlock(R3ForLoopBlock<'_>),
    ForLoopBlockEmpty(R3ForLoopBlockEmpty<'_>),
    HostElement(R3HostElement<'_>),
    HoverDeferredTrigger(R3HoverDeferredTrigger<'_>),
    IfBlockBranch(R3IfBlockBranch<'_>),
    InteractionDeferredTrigger(R3InteractionDeferredTrigger<'_>),
    LetDeclaration(R3LetDeclaration<'_>),
    PropertyRead(PropertyRead<'_>),
    Reference(R3Reference<'_>),
    SafePropertyRead(SafePropertyRead<'_>),
    SwitchBlockCaseGroup(R3SwitchBlockCaseGroup<'_>),
    Template(R3Template<'_>),
    TextAttribute(R3TextAttribute<'_>),
    Variable(R3Variable<'_>),
    ViewportDeferredTrigger(R3ViewportDeferredTrigger<'_>),
}
