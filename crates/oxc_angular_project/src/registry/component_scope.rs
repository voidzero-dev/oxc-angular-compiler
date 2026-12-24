//! The scopes of components.
//!
//! Owner: graph. Ported from `@angular/compiler-cli`, `src/ngtsc/scope/src/standalone.ts`,
//! `scope/src/selectorless_scope.ts` and `scope/src/component_scope.ts`, and the part of
//! `scope/src/local.ts` that knows which NgModule declares a class (`declarationToModule`).
//!
//! The NgModule is asked first, so a standalone component that one declares, which is an error, has
//! the scope of the NgModule. The selectorless scope comes before the standalone one.

use oxc_angular_binder::dom_element_schema::SchemaMetadata;

use super::Registry;
use crate::ids::{ClassId, FileId};
use crate::reference::Reference;

/// What the template of a component can use (`ComponentScope`).
#[derive(Clone, Debug)]
pub enum ComponentScope<'p> {
    /// The compilation scope of the NgModule that declares it. A directive has one too.
    NgModule(ClassId),
    /// The scope of a standalone component.
    Standalone(StandaloneScope<'p>),
    /// The scope of a component whose template names directives by their class.
    Selectorless(SelectorlessScope<'p>),
}

/// The scope of a standalone component.
#[derive(Clone, Debug, Default)]
pub struct StandaloneScope<'p> {
    /// The component itself, and what it imports: the NgModules too, each before what it exports.
    pub dependencies: Vec<Dependency<'p>>,
    /// What it imports for `@defer` blocks only.
    pub deferred_dependencies: Vec<Dependency<'p>>,
    /// Its schemas.
    pub schemas: &'p [SchemaMetadata],
    /// Whether an import has an error.
    pub is_poisoned: bool,
    /// The files that this was made from, sorted.
    pub files: Vec<FileId>,
}

/// The scope of a selectorless component.
#[derive(Clone, Debug, Default)]
pub struct SelectorlessScope<'p> {
    /// The names of the file that are a directive or pipe, in the order in which upstream finds
    /// them.
    pub dependencies: Vec<(&'p str, Dependency<'p>)>,
    /// Its schemas.
    pub schemas: &'p [SchemaMetadata],
    /// Whether a name has an error.
    pub is_poisoned: bool,
    /// The files that this was made from, sorted.
    pub files: Vec<FileId>,
}

/// A class of a scope (`DirectiveMeta | PipeMeta | NgModuleMeta`).
#[derive(Clone, Debug)]
pub struct Dependency<'p> {
    /// The class. Upstream has the reference of the list for what a component imports and an
    /// NgModule declares, and for a standalone class of a source file that an NgModule imports that
    /// to the class itself ([`Reference::to`]).
    pub reference: Reference<'p>,
    /// What it is there.
    pub kind: DependencyKind,
    /// Whether it is only for `@defer` blocks.
    pub deferral: Deferral<'p>,
}

/// What a class of a scope is (`MetaKind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DependencyKind {
    /// A directive or component.
    Directive,
    /// A pipe.
    Pipe,
    /// An NgModule.
    NgModule,
}

/// Whether a class can only be used in a `@defer` block.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Deferral<'p> {
    /// It can be used anywhere.
    #[default]
    None,
    /// It is in `deferredImports` (`isExplicitlyDeferred`).
    AnyBlock,
    /// It is in `deferredImports` of these blocks (`deferredBlocks`).
    Blocks(Vec<&'p str>),
}

/// Finds the scope of a component or directive.
///
/// Not ported yet: there is none.
pub(super) fn resolve<'p>(_registry: &Registry<'p>, _class: ClassId) -> Option<ComponentScope<'p>> {
    None
}
