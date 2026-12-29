//! Which NgModules declare a class, and by which module the NgModules of packages are known.
//!
//! Owner: graph. Ported from `@angular/compiler-cli`, `src/ngtsc/scope/src/local.ts`:
//! `declarationToModule`, `duplicateDeclarations` and `modulesWithStructuralErrors`, and
//! `scope/src/dependency.ts`: the `cache` of the `MetadataDtsModuleScopeResolver`.
//!
//! This is what a scope depends on without a reference that leads to it: an NgModule in any source file can
//! declare a class. So it is made for all source files at once, and [`Project::update`] compares it
//! with the one before.
//!
//! # Owners
//!
//! What an NgModule of a declaration file exports is known by the module that the NgModule is known
//! by. Upstream makes the scope of such an NgModule once for the program, so that is the module of the
//! first reference that asks for it. If a dialog module of a package exports a portal module of
//! another entry point, and the first component of the program imports the dialog module, then all
//! check files import the directives of the portal module from the entry point of the dialog. That is an
//! error if this one does not export them, also for a component that imports the portal module.
//!
//! [`Project::update`]: crate::project::Project::update
//! [`Project::sources`]: crate::project::Project::sources

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use super::Registry;
use crate::ids::{ClassId, FileId};
use crate::project::publish;
use crate::reference::Owner;

/// The NgModules that declare the classes of a project, without those that have an error in a list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Declarations {
    /// For each class that is in the `declarations` of an NgModule, these in the order of
    /// [`Project::sources`]. Nearly always it is one.
    by_class: FxHashMap<ClassId, Vec<ClassId>>,
    /// The classes of the source files with an error in a list, sorted, and whether they are only
    /// poisoned. The others are no NgModule or directive because of it.
    with_errors: Vec<(ClassId, bool)>,
    /// The module by which each NgModule of a declaration file is known that is used.
    owners: FxHashMap<ClassId, KnownOwner>,
}

/// An [`Owner`] of a reference in a source file, which has no parent.
#[derive(Clone, Debug, PartialEq, Eq)]
enum KnownOwner {
    None,
    Module { specifier: Box<str>, from: FileId },
    Ambient,
}

impl KnownOwner {
    fn new(owner: Owner<'_>) -> Self {
        match owner {
            Owner::None | Owner::Parent => Self::None,
            Owner::Module { specifier, from } => Self::Module { specifier: specifier.into(), from },
            Owner::Ambient => Self::Ambient,
        }
    }

    fn get(&self) -> Owner<'_> {
        match self {
            Self::None => Owner::None,
            Self::Module { specifier, from } => Owner::Module { specifier, from: *from },
            Self::Ambient => Owner::Ambient,
        }
    }

    /// Whether a check file has the same for both: not the file that has the specifier.
    fn is_same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Module { specifier, .. }, Self::Module { specifier: other, .. }) => {
                specifier == other
            }
            _ => self == other,
        }
    }
}

/// Visits the NgModules in the order in which upstream asks for their scopes.
struct Visitor<'r, 'p> {
    registry: &'r Registry<'p>,
    visited: FxHashSet<ClassId>,
    owners: FxHashMap<ClassId, KnownOwner>,
}

impl<'p> Visitor<'_, 'p> {
    fn visit(&mut self, class: ClassId, owner: Owner<'p>) {
        if !self.visited.insert(class) || self.registry.ng_module(class).is_none() {
            return;
        }
        let lists = self.registry.ng_module_lists(class);
        if self.registry.is_in_declaration_file(class) {
            self.owners.insert(class, KnownOwner::new(owner));
            for reference in &lists.exports.references {
                self.visit(reference.class, reference.known_by(owner));
            }
        } else {
            for reference in lists.imports.references.iter().chain(&lists.exports.references) {
                self.visit(reference.class, reference.owner);
            }
        }
    }
}

impl Declarations {
    fn of(registry: &Registry<'_>) -> Self {
        let sources = registry.project().sources();
        let found = sources.par_iter().with_min_len(16).map(|&file| {
            let mut declared = Vec::new();
            let mut with_errors = Vec::new();
            let mut add = |class| {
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
            };
            registry.project().keep_files(|| registry.project().classes(file).for_each(&mut add));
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
        declarations.owners = declarations.owners(registry);
        declarations
    }

    /// See the [module's documentation](self).
    fn owners(&self, registry: &Registry<'_>) -> FxHashMap<ClassId, KnownOwner> {
        let (visited, owners) = (FxHashSet::default(), FxHashMap::default());
        let mut visitor = Visitor { registry, visited, owners };
        registry.for_each_asked_ng_module(&|class| self.of_class(class), &mut |class, owner| {
            visitor.visit(class, owner);
        });
        visitor.owners
    }

    /// The NgModules that declare a class.
    fn of_class(&self, class: ClassId) -> &[ClassId] {
        self.by_class.get(&class).map_or(&[], Vec::as_slice)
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
            for (&class, owner) in &known.owners {
                if !other.owners.get(&class).is_some_and(|other| other.is_same(owner)) {
                    add(class);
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
        self.declarations().of_class(class)
    }

    /// The NgModule that declares a class. `None` if none does or several do.
    pub fn declaring_ng_module(&self, class: ClassId) -> Option<ClassId> {
        match self.declaring_ng_modules(class) {
            [ng_module] => Some(*ng_module),
            _ => None,
        }
    }

    /// The module by which an NgModule of a declaration file is known in the whole program. `None` if
    /// no source file uses it.
    pub(super) fn owner_in_program(&self, class: ClassId) -> Option<Owner<'p>> {
        self.declarations().owners.get(&class).map(KnownOwner::get)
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
