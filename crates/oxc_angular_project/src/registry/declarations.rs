//! Which NgModules declare a class.
//!
//! Owner: graph. Ported from `@angular/compiler-cli`, `src/ngtsc/scope/src/local.ts`:
//! `declarationToModule`, `duplicateDeclarations` and `modulesWithStructuralErrors`.
//!
//! This is what a scope depends on without a reference that leads to it: an NgModule in any source file can
//! declare a class. So it is made for all source files at once, and [`Project::update`] compares it
//! with the one before.
//!
//! [`Project::update`]: crate::project::Project::update
//! [`Project::sources`]: crate::project::Project::sources

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use super::Registry;
use crate::ids::ClassId;
use crate::project::publish;

/// The NgModules that declare the classes of a project, without those that have an error in a list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Declarations {
    /// For each class that is in the `declarations` of an NgModule, these in the order of
    /// [`Project::sources`]. Nearly always it is one.
    by_class: FxHashMap<ClassId, Vec<ClassId>>,
    /// The classes of the source files with an error in a list, sorted, and whether they are only
    /// poisoned. The others are no NgModule or directive because of it.
    with_errors: Vec<(ClassId, bool)>,
}

impl Declarations {
    fn of(registry: &Registry<'_>) -> Self {
        let sources = registry.project().sources();
        let found = sources.par_iter().with_min_len(16).map(|&file| {
            let mut declared = Vec::new();
            let mut with_errors = Vec::new();
            for class in registry.project().classes(file) {
                let record = registry.class(class);
                if record.ng_module.is_some() {
                    if registry.ng_module(class).is_some() {
                        let list = &registry.ng_module_lists(class).declarations.references;
                        declared.extend(list.iter().map(|reference| (reference.class, class)));
                    } else {
                        with_errors.push((class, false));
                    }
                }
                if record.directive.is_some() {
                    if registry.own_directive(class).is_none() {
                        with_errors.push((class, false));
                    } else if registry.is_poisoned(class) {
                        with_errors.push((class, true));
                    }
                }
            }
            (declared, with_errors)
        });
        let mut declarations = Self::default();
        for (declared, with_errors) in found.collect::<Vec<_>>() {
            for (class, ng_module) in declared {
                let ng_modules = declarations.by_class.entry(class).or_default();
                if !ng_modules.contains(&ng_module) {
                    ng_modules.push(ng_module);
                }
            }
            declarations.with_errors.extend(with_errors);
        }
        declarations.with_errors.sort_unstable();
        declarations.with_errors.dedup();
        declarations
    }

    /// The classes for which something else is known here than in `other`, and the NgModules that
    /// declare one of them.
    pub(crate) fn differences(&self, other: &Self, add: &mut dyn FnMut(ClassId)) {
        for (known, other) in [(self, other), (other, self)] {
            for (&class, ng_modules) in &known.by_class {
                if other.by_class.get(&class) != Some(ng_modules) {
                    add(class);
                    ng_modules.iter().copied().for_each(&mut *add);
                }
            }
            for error in &known.with_errors {
                if other.with_errors.binary_search(error).is_err() {
                    add(error.0);
                }
            }
        }
    }
}

impl<'p> Registry<'p> {
    /// Which NgModules declare the classes of the project.
    pub(crate) fn declarations(&self) -> &'p Declarations {
        publish(self.project().declarations_slot(), || Declarations::of(self))
    }

    /// The NgModules that have a class in their `declarations`, in the order of
    /// [`Project::sources`]. More than one is an error.
    pub fn declaring_ng_modules(&self, class: ClassId) -> &'p [ClassId] {
        self.declarations().by_class.get(&class).map_or(&[], Vec::as_slice)
    }

    /// The NgModule that declares a class. `None` if none does or several do.
    pub fn declaring_ng_module(&self, class: ClassId) -> Option<ClassId> {
        match self.declaring_ng_modules(class) {
            [ng_module] => Some(*ng_module),
            _ => None,
        }
    }

    /// Whether an NgModule is one of the first two that declare the same class
    /// (`modulesWithStructuralErrors`): upstream does not mark a third one.
    pub(super) fn has_duplicate_declarations(&self, class: ClassId) -> bool {
        self.ng_module_lists(class).declarations.references.iter().any(|reference| {
            let ng_modules = self.declaring_ng_modules(reference.class);
            ng_modules.len() > 1 && ng_modules[..2].contains(&class)
        })
    }
}
