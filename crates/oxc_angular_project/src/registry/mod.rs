//! What the classes of a project mean to each other: metadata with references resolved, and scopes.
//!
//! Owner: graph. Ported from `@angular/compiler-cli`, `src/ngtsc/metadata/src/registry.ts` and
//! `api.ts` (`MetadataReader`), and the modules below.
//!
//! A [`Registry`] borrows a project and lives until the next update of it. It computes what it is
//! asked for, once, in any order and on any thread, and keeps it for each class. After an edit, a new
//! registry therefore costs what the check files that are made again need, and nothing for the
//! rest of the project.
//!
//! | module                 | upstream                                                          |
//! | ---------------------- | ----------------------------------------------------------------- |
//! | [`lists`]              | `annotations/ng_module/src/handler.ts` (`resolveTypeList`), `annotations/component/src/util.ts` (`validateAndFlattenComponentImports`), `annotations/directive/src/shared.ts` (`extractHostDirectives`) |
//! | [`host_directives`]    | `metadata/src/host_directives_resolver.ts`                        |
//! | [`ng_module_scope`]    | `scope/src/local.ts`, `scope/src/dependency.ts`                   |
//! | [`component_scope`]    | `scope/src/standalone.ts`, `scope/src/selectorless_scope.ts`, `scope/src/component_scope.ts` |
//! | [`emitter`]            | `imports/src/emitter.ts`                                          |
//!
//! # Cycles
//!
//! NgModules, base classes and host directives can depend on themselves, which is an error. A value
//! is computed without a lock and then published (see [`crate::project`]), with the classes that are
//! being computed as an argument, never in the registry. What the members of a cycle get depends
//! on where upstream enters it: it visits the classes in the order of [`Project::sources`].

use std::sync::{Arc, OnceLock};

use oxc_angular_compiler::pipeline::selector::CssSelector;

use crate::diagnostics::Diagnostic;
use crate::ids::{ClassId, FileId};
use crate::inheritance::{FlatDirective, flatten};
use crate::project::{Project, publish};
use crate::record::{BaseClass, ClassRecord, DirectiveRecord, NgModuleRecord, PipeRecord};
use crate::reference::Reference;
use crate::slots::Slots;

pub mod component_scope;
pub mod emitter;
pub mod host_directives;
pub mod lists;
pub mod ng_module_scope;

pub use component_scope::{
    ComponentScope, Deferral, Dependency, DependencyKind, SelectorlessScope, StandaloneScope,
};
pub use emitter::{EmitInto, Emitted, ImportFlags};
pub use host_directives::{HostDirective, MatchedHostDirective};
pub use lists::{ClassList, DirectiveLists, NgModuleLists};
pub use ng_module_scope::{NgModuleScope, ScopeData};

/// The base class of a class, resolved.
#[derive(Clone, Debug)]
pub enum ResolvedBase<'p> {
    /// It has none.
    None,
    /// A class.
    Class(Reference<'p>),
    /// The expression is no class that is known (`'dynamic'`).
    Dynamic,
}

/// The metadata and scopes of a project; see the [module's documentation](self).
pub struct Registry<'p> {
    project: &'p Project,
    /// What was computed of the classes of a file, by the file's id.
    files: Slots<OnceLock<Box<[ClassSlot<'p>]>>>,
}

/// What was computed of a class.
#[derive(Default)]
struct ClassSlot<'p> {
    key: OnceLock<Box<str>>,
    selector: OnceLock<Arc<[CssSelector]>>,
    base: OnceLock<ResolvedBase<'p>>,
    directive_lists: OnceLock<Box<DirectiveLists<'p>>>,
    ng_module_lists: OnceLock<Box<NgModuleLists<'p>>>,
    directive: OnceLock<Option<Box<FlatDirective<'p>>>>,
    host_directives: OnceLock<Vec<MatchedHostDirective<'p>>>,
    ng_module_scope: OnceLock<Option<Box<NgModuleScope<'p>>>>,
    component_scope: OnceLock<Option<Box<ComponentScope<'p>>>>,
}

impl<'p> Registry<'p> {
    /// The registry of a project. It has computed nothing.
    pub fn new(project: &'p Project) -> Self {
        Self { project, files: Slots::default() }
    }

    /// The project.
    pub fn project(&self) -> &'p Project {
        self.project
    }

    fn slot(&self, class: ClassId) -> &ClassSlot<'p> {
        let classes = self.files.get(class.file.0).get_or_init(|| {
            let classes = self.project.classes(class.file);
            classes.map(|_| ClassSlot::default()).collect()
        });
        &classes[class.index as usize]
    }

    /// The record of a class.
    pub fn class(&self, class: ClassId) -> &'p ClassRecord {
        self.project.class(class)
    }

    /// The own metadata of a directive or component, without what it inherits
    /// (`getDirectiveMetadata`).
    ///
    /// Upstream stops at an error in the `hostDirectives` of a source file, so such a class is no
    /// directive for anything that uses it. The code that resolves the lists has to use the record.
    pub fn own_directive(&self, class: ClassId) -> Option<&'p DirectiveRecord> {
        let directive = self.class(class).directive.as_deref()?;
        let is_unreadable = directive.host_directives.is_some()
            && !self.is_in_declaration_file(class)
            && self.directive_lists(class).has_host_directive_errors;
        (!is_unreadable).then_some(directive)
    }

    /// The metadata of a pipe (`getPipeMetadata`).
    pub fn pipe(&self, class: ClassId) -> Option<&'p PipeRecord> {
        self.class(class).pipe.as_deref()
    }

    /// The metadata of an NgModule (`getNgModuleMetadata`).
    ///
    /// Upstream stops at an error in a list of a source file, so such a class is no NgModule for
    /// anything that uses it. The code that resolves the lists has to use the record.
    pub fn ng_module(&self, class: ClassId) -> Option<&'p NgModuleRecord> {
        let ng_module = self.class(class).ng_module.as_deref()?;
        let is_unreadable = !self.is_in_declaration_file(class) && {
            let lists = self.ng_module_lists(class);
            [&lists.declarations, &lists.imports, &lists.exports].iter().any(|l| l.has_errors)
        };
        (!is_unreadable).then_some(ng_module)
    }

    fn is_in_declaration_file(&self, class: ClassId) -> bool {
        self.project.record(class.file).is_some_and(|file| file.is_declaration_file)
    }

    /// The metadata of a directive or component with what it inherits
    /// (`TypeCheckScopeRegistry.getTypeCheckDirectiveMetadata`).
    pub fn directive(&self, class: ClassId) -> Option<&FlatDirective<'p>> {
        publish(&self.slot(class).directive, || flatten(self, class).map(Box::new)).as_deref()
    }

    /// The key of a class: `<file>#<offset of its name>`. A check file has it for each class, and
    /// it is the [`ref_key`] of the binder.
    ///
    /// [`ref_key`]: oxc_angular_binder::t2_api::DirectiveMeta::ref_key
    pub fn class_key(&self, class: ClassId) -> &str {
        publish(&self.slot(class).key, || {
            let start = self.class(class).place.0.name.start;
            format!("{}#{start}", self.project.path(class.file)).into()
        })
    }

    /// The parts of the selector of a directive. All scopes that have it share them.
    pub fn selector(&self, class: ClassId) -> &Arc<[CssSelector]> {
        publish(&self.slot(class).selector, || {
            let selector = self.own_directive(class).and_then(|own| own.selector.as_deref());
            selector.map(CssSelector::parse).unwrap_or_default().into()
        })
    }

    /// The base class of a class.
    ///
    /// Not ported yet: a class that extends something has a dynamic base class.
    pub fn base_class(&self, class: ClassId) -> &ResolvedBase<'p> {
        publish(&self.slot(class).base, || match &self.class(class).base {
            BaseClass::None => ResolvedBase::None,
            BaseClass::Extends(_) => ResolvedBase::Dynamic,
        })
    }

    /// What the lists in the decorator of a directive or component have.
    pub fn directive_lists(&self, class: ClassId) -> &DirectiveLists<'p> {
        let slot = &self.slot(class).directive_lists;
        let lists: &Box<_> = publish(slot, || Box::new(lists::directive_lists(self, class)));
        lists
    }

    /// What the lists in the decorator of an NgModule have.
    pub fn ng_module_lists(&self, class: ClassId) -> &NgModuleLists<'p> {
        let slot = &self.slot(class).ng_module_lists;
        let lists: &Box<_> = publish(slot, || Box::new(lists::ng_module_lists(self, class)));
        lists
    }

    /// The host directives of a directive, and those of its host directives, in the order in which
    /// they are matched (`HostDirectivesResolver.resolve`).
    pub fn host_directives(&self, class: ClassId) -> &[MatchedHostDirective<'p>] {
        publish(&self.slot(class).host_directives, || host_directives::resolve(self, class))
    }

    /// The scope of an NgModule (`LocalModuleScopeRegistry.getScopeOfModule`,
    /// `MetadataDtsModuleScopeResolver.resolve`). `None` if the class is no NgModule.
    pub fn ng_module_scope(&self, class: ClassId) -> Option<&NgModuleScope<'p>> {
        publish(&self.slot(class).ng_module_scope, || {
            ng_module_scope::resolve(self, class).map(Box::new)
        })
        .as_deref()
    }

    /// The scope of the template of a component (`ComponentScopeReader.getScopeForComponent`), or of
    /// the host of a directive that an NgModule declares. `None` for another directive, if the
    /// class is not of a source file, and if it is not standalone and in no NgModule or in two.
    pub fn component_scope(&self, class: ClassId) -> Option<&ComponentScope<'p>> {
        publish(&self.slot(class).component_scope, || {
            component_scope::resolve(self, class).map(Box::new)
        })
        .as_deref()
    }

    /// The errors in what the classes of a source file list: `imports` that are not standalone,
    /// declarations in two NgModules, host directives that are none.
    ///
    /// Not ported yet: there are none.
    pub fn diagnostics(&self, _file: FileId) -> Vec<Diagnostic> {
        Vec::new()
    }
}
