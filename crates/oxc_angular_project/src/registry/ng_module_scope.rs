//! The scopes of NgModules.
//!
//! Owner: graph. Ported from `@angular/compiler-cli`, `src/ngtsc/scope/src/local.ts` for the
//! NgModules of source files, and `scope/src/dependency.ts` for those of declaration files.
//!
//! If two NgModules declare the same class, both are poisoned.

use oxc_angular_binder::dom_element_schema::SchemaMetadata;

use super::{Dependency, Registry};
use crate::ids::{ClassId, FileId};

/// The directives and pipes of a scope (`ScopeData`).
#[derive(Clone, Debug, Default)]
pub struct ScopeData<'p> {
    /// The directives, then the pipes, each class once. In the scope of an NgModule of a
    /// declaration file they can have [`Owner::Parent`](crate::reference::Owner::Parent).
    pub dependencies: Vec<Dependency<'p>>,
    /// Whether something in it has an error.
    pub is_poisoned: bool,
}

/// The scope of an NgModule (`LocalModuleScope`, `ExportScope`).
#[derive(Clone, Debug, Default)]
pub struct NgModuleScope<'p> {
    /// What the components see that it declares. `None` for an NgModule of a declaration file.
    pub compilation: Option<ScopeData<'p>>,
    /// What an NgModule or component that imports it gets.
    pub exported: ScopeData<'p>,
    /// Its schemas.
    pub schemas: &'p [SchemaMetadata],
    /// The files that this was made from, sorted.
    pub files: Vec<FileId>,
}

/// Finds the scope of an NgModule. `None` if the class is none.
///
/// Not ported yet: there is none.
pub(super) fn resolve<'p>(_registry: &Registry<'p>, _class: ClassId) -> Option<NgModuleScope<'p>> {
    None
}
