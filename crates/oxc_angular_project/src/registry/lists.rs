//! The classes that a decorator lists.
//!
//! Owner: graph. Ported from `@angular/compiler-cli`, `src/ngtsc/annotations/ng_module/src/handler.ts`
//! (`resolveTypeList`), `annotations/component/src/util.ts`
//! (`validateAndFlattenComponentImports`) and `annotations/directive/src/shared.ts`
//! (`extractHostDirectives`), with the part of `partial_evaluator` that goes on in other files.
//! `metadata/src/util.ts` (`extraReferenceFromTypeQuery`) for the lists of declaration files: a class
//! that such a file declares, or imports by a relative specifier, has [`Owner::Parent`] there.
//!
//! [`Owner::Parent`]: crate::reference::Owner::Parent

use super::{HostDirective, Registry};
use crate::ids::{ClassId, FileId};
use crate::reference::Reference;

/// The classes of a list.
#[derive(Clone, Debug, Default)]
pub struct ClassList<'p> {
    /// The classes in their order. Nested lists are flat, and a class can be there twice.
    pub references: Vec<Reference<'p>>,
    /// Whether something in it is no class.
    ///
    /// In a source file that is an error. A component with such `imports` or `deferredImports` is
    /// poisoned, and an NgModule with such a list is none, see [`Registry::ng_module`]. In a
    /// declaration file an NgModule is poisoned if this is so for its `exports`; the other two
    /// lists only lack the class.
    pub has_errors: bool,
    /// The files that were looked into, sorted.
    pub files: Vec<FileId>,
}

/// The lists of a directive or component.
#[derive(Clone, Debug, Default)]
pub struct DirectiveLists<'p> {
    /// `imports`, unless there are none, or the component is not standalone, which is an error.
    /// Without the foreign components.
    pub imports: Option<ClassList<'p>>,
    /// All classes of `deferredImports`.
    pub deferred_imports: Option<ClassList<'p>>,
    /// `deferredImports`, if it is given for each block: the name of the block, and the places of
    /// its classes in `deferred_imports`.
    pub deferred_imports_by_block: Option<Vec<(&'p str, Vec<u32>)>>,
    /// `hostDirectives`, unless there are none. Not those of its base classes.
    pub host_directives: Option<Vec<HostDirective<'p>>>,
    /// Whether `hostDirectives` has something that is no directive.
    ///
    /// In a source file that is an error, and the class is no directive, see
    /// [`Registry::own_directive`]. In a declaration file the directive is poisoned, unless
    /// none of its host directives is found: then it has none, and this is `false`.
    pub has_host_directive_errors: bool,
}

/// The lists of an NgModule.
#[derive(Clone, Debug, Default)]
pub struct NgModuleLists<'p> {
    /// `declarations`.
    pub declarations: ClassList<'p>,
    /// `imports`.
    pub imports: ClassList<'p>,
    /// `exports`.
    pub exports: ClassList<'p>,
}

/// Resolves the lists of a directive or component.
///
/// Not ported yet: there are none.
pub(super) fn directive_lists<'p>(_registry: &Registry<'p>, _class: ClassId) -> DirectiveLists<'p> {
    DirectiveLists::default()
}

/// Resolves the lists of an NgModule.
///
/// Not ported yet: they are empty.
pub(super) fn ng_module_lists<'p>(_registry: &Registry<'p>, _class: ClassId) -> NgModuleLists<'p> {
    NgModuleLists::default()
}
