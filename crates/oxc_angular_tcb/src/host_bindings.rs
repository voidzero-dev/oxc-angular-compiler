//! Ported from `@angular/compiler`, `src/typecheck/host_bindings.ts`.
//!
//! What is there: the types that describe the host bindings of a class. The spans are bytes of the
//! class's file, like those of its AST, and so are the spans of the nodes made from them:
//! `TcbTypeCheckBlockMetadata::host_offsets` maps them.

use oxc_allocator::Allocator;
use oxc_angular_compiler::ast::r3::R3HostElement;
use oxc_span::Span;

/// Comment attached to an AST node that serves as a guard to distinguish nodes
/// used for type checking host bindings from ones used for templates.
pub const HOST_BINDING_GUARD_COMMENT_TEXT: &str = "hostBindingsBlockGuard";

/// Represents information extracted from the source AST.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceNode<'t> {
    /// A string or an identifier.
    Static(StaticSourceNode<'t>),
    /// Anything else (`unspecified`).
    Unspecified {
        /// Location information about the node.
        source_span: Span,
    },
}

/// The kind of a [`StaticSourceNode`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StaticSourceKind {
    /// A string literal.
    String,
    /// An identifier.
    Identifier,
}

/// A `SourceNode` which represents a static expression.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticSourceNode<'t> {
    /// What it is.
    pub kind: StaticSourceKind,
    /// Raw source code of the node (e.g. strings include the quotes).
    pub source: &'t str,
    /// Actual text of the node (e.g. value inside the quotes in strings).
    pub text: &'t str,
    /// Location information about the node.
    pub source_span: Span,
}

/// A single binding inside the `host` object of a directive.
#[derive(Clone, Debug)]
pub struct HostObjectLiteralBinding<'t> {
    /// Node representing the key of the binding.
    pub key: SourceNode<'t>,
    /// Node representing the value of the binding.
    pub value: SourceNode<'t>,
    /// Location information about the entire binding.
    pub source_span: Span,
}

/// A single binding declared by a `@HostListener` decorator on a class member.
#[derive(Clone, Debug)]
pub struct HostListenerDecorator<'t> {
    /// Node declaring the name of the event (e.g. first argument of `@HostListener`).
    pub event_name: Option<SourceNode<'t>>,
    /// Node representing the name of the member that was decorated.
    pub member_name: StaticSourceNode<'t>,
    /// Location information about the member that the decorator is set on.
    pub member_span: Span,
    /// Arguments passed to the event.
    pub arguments: Vec<SourceNode<'t>>,
    /// Location information about the decorator.
    pub decorator_span: Span,
}

/// A single binding declared by the `@HostBinding` decorator on a class member.
#[derive(Clone, Debug)]
pub struct HostBindingDecorator<'t> {
    /// Node representing the name of the member that was decorated.
    pub member_name: StaticSourceNode<'t>,
    /// Location information about the member that the decorator is set on.
    pub member_span: Span,
    /// Arguments passed into the decorator.
    pub arguments: Vec<SourceNode<'t>>,
    /// Location information about the decorator.
    pub decorator_span: Span,
}

/// The kind of a class that has host bindings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostClassKind {
    /// `@Component`.
    Component,
    /// `@Directive`.
    Directive,
}

/// Creates an AST node that represents the host element of a directive.
/// Can return `None` if there are no valid bindings to be checked.
///
/// `name_span` is the span of the class name, which becomes the span of the node.
#[expect(clippy::todo, unused_variables, reason = "not ported yet")]
pub fn create_host_element<'a>(
    allocator: &'a Allocator,
    kind: HostClassKind,
    selector: Option<&str>,
    name_span: Span,
    host_object_literal_bindings: &[HostObjectLiteralBinding<'_>],
    host_binding_decorators: &[HostBindingDecorator<'_>],
    host_listener_decorators: &[HostListenerDecorator<'_>],
) -> Option<R3HostElement<'a>> {
    todo!("port createHostElement")
}

/// Creates the condition around the block of a host element, by which the type checker's queries
/// tell it from the block of a template.
pub fn create_host_bindings_block_guard() -> String {
    format!("(true /*{HOST_BINDING_GUARD_COMMENT_TEXT}*/)")
}
