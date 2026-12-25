//! The scopes of NgModules.
//!
//! Owner: graph. Ported from `@angular/compiler-cli`, `src/ngtsc/scope/src/local.ts` for the
//! NgModules of source files, and `scope/src/dependency.ts` for those of declaration files.
//!
//! If two NgModules declare the same class, both are poisoned.
//!
//! # Cycles
//!
//! An NgModule whose `imports` or `exports` lead back to it is an error, and what each member of
//! the cycle gets depends on where upstream enters it: it asks for the scopes in the order of the
//! classes. So the scopes that lead to no cycle are made on their own, each once and by any thread,
//! which is the case of every project without errors. When a cycle is found, all scopes are made
//! in upstream's order (`InOrder`).

use std::collections::hash_map::Entry;

use oxc_angular_binder::dom_element_schema::SchemaMetadata;
use rustc_hash::FxHashMap;

use super::errors::{DeclaredBy, ListKind, ScopeErrors};
use super::lists::merge_files;
use super::{Deferral, Dependency, DependencyKind, Registry};
use crate::diagnostics::Diagnostic;
use crate::ids::{ClassId, FileId};
use crate::record::{Expression, NgModuleRecord};
use crate::reference::{Owner, Reference};

/// The directives and pipes of a scope (`ScopeData`).
#[derive(Clone, Debug, Default)]
pub struct ScopeData<'p> {
    /// The directives, then the pipes, each class once. In the scope of an NgModule of a
    /// declaration file they can have [`Owner::Parent`](crate::reference::Owner::Parent), and are
    /// in the order of its `exports`, where a class can be twice.
    pub dependencies: Vec<Dependency<'p>>,
    /// Whether something in it has an error.
    pub is_poisoned: bool,
}

impl ScopeData<'_> {
    /// Whether it has a class.
    pub fn has(&self, class: ClassId) -> bool {
        self.dependencies.iter().any(|dependency| dependency.reference.class == class)
    }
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
    /// The errors in its lists (`getDiagnosticsOfModule`).
    pub diagnostics: Vec<Diagnostic>,
    /// The files that this was made from, sorted.
    pub files: Vec<FileId>,
}

/// The scope of an NgModule. `None` if the class is none.
pub(super) fn find<'r, 'p>(
    registry: &'r Registry<'p>,
    class: ClassId,
) -> Option<&'r NgModuleScope<'p>> {
    let slot = &registry.slot(class).ng_module_scope;
    let known = slot.get().is_some() || find_without_cycle(registry, class, &mut Vec::new());
    if !known {
        make_all(registry);
    }
    slot.get().and_then(Option::as_deref)
}

/// Makes the scope of an NgModule and those that it needs. `path` has the NgModules that need it.
/// Returns whether that is possible: not if they lead back to one of the path.
fn find_without_cycle(registry: &Registry<'_>, class: ClassId, path: &mut Vec<ClassId>) -> bool {
    let slot = &registry.slot(class).ng_module_scope;
    if slot.get().is_some() {
        return true;
    }
    if registry.ng_module(class).is_none() {
        slot.get_or_init(|| None);
        return true;
    }
    if path.contains(&class) {
        return false;
    }
    path.push(class);
    let lists = registry.ng_module_lists(class);
    let is_foreign = registry.is_in_declaration_file(class);
    let imports = lists.imports.references.iter().filter(|_| !is_foreign);
    let is_possible = imports.chain(&lists.exports.references).all(|reference| {
        // An error about something that is not standalone names the NgModule that has it.
        let needed = match registry.is_standalone(reference.class) {
            Some(false) if !is_foreign => registry.declaring_ng_module(reference.class),
            _ => Some(reference.class),
        };
        needed.is_none_or(|needed| find_without_cycle(registry, needed, path))
    });
    path.pop();
    if is_possible {
        let scope = make(registry, class, &mut Finished(registry));
        slot.get_or_init(|| scope.map(Box::new));
    }
    is_possible
}

/// What an NgModule that is imported or exported is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Found {
    /// The class is no NgModule.
    Nothing,
    /// Its scope is being made (`IN_PROGRESS_RESOLUTION`).
    Cycle,
    /// It has a scope.
    Scope,
}

/// Where an NgModule finds the scopes of others.
trait Scopes<'p> {
    /// Gives the scope of a class to `visit`, if there is one.
    fn find(&mut self, class: ClassId, visit: &mut dyn FnMut(&NgModuleScope<'p>)) -> Found;
}

/// All scopes that are needed are there.
struct Finished<'r, 'p>(&'r Registry<'p>);

impl<'p> Scopes<'p> for Finished<'_, 'p> {
    fn find(&mut self, class: ClassId, visit: &mut dyn FnMut(&NgModuleScope<'p>)) -> Found {
        match self.0.slot(class).ng_module_scope.get().and_then(Option::as_deref) {
            Some(scope) => {
                visit(scope);
                Found::Scope
            }
            None => Found::Nothing,
        }
    }
}

/// The scope of a class while the scopes are made one after the other.
enum Progress<'p> {
    /// `IN_PROGRESS_RESOLUTION`
    Started,
    /// `None` if the class is no NgModule.
    Finished(Option<Box<NgModuleScope<'p>>>),
}

/// The scopes are made when they are asked for, one after the other.
struct InOrder<'r, 'p> {
    registry: &'r Registry<'p>,
    scopes: FxHashMap<ClassId, Progress<'p>>,
}

impl InOrder<'_, '_> {
    /// `getScopeOfModuleReference`
    fn make(&mut self, class: ClassId) {
        if !self.scopes.contains_key(&class) {
            self.scopes.insert(class, Progress::Started);
            let scope = make(self.registry, class, self).map(Box::new);
            self.scopes.insert(class, Progress::Finished(scope));
        }
    }
}

impl<'p> Scopes<'p> for InOrder<'_, 'p> {
    fn find(&mut self, class: ClassId, visit: &mut dyn FnMut(&NgModuleScope<'p>)) -> Found {
        self.make(class);
        match self.scopes.get(&class) {
            Some(Progress::Finished(Some(scope))) => {
                visit(scope);
                Found::Scope
            }
            Some(Progress::Finished(None)) => Found::Nothing,
            Some(Progress::Started) | None => Found::Cycle,
        }
    }
}

/// Makes the scopes of all NgModules of the source files in the order in which upstream asks for
/// them.
fn make_all(registry: &Registry<'_>) {
    let mut scopes = InOrder { registry, scopes: FxHashMap::default() };
    let declaring = |class| registry.declaring_ng_modules(class);
    registry.for_each_asked_ng_module(&declaring, &mut |class, _| scopes.make(class));
    let mut scopes: Vec<_> = scopes
        .scopes
        .into_iter()
        .map(|(class, progress)| match progress {
            Progress::Finished(scope) => (class, scope),
            Progress::Started => (class, None),
        })
        .collect();
    // What a member of a cycle is made from is known only once the cycle is through. All scopes with
    // an error depend on all of the files, so that any change makes them again.
    let has_error = |scope: &NgModuleScope<'_>| scope.exported.is_poisoned;
    let with_errors = scopes.iter().filter_map(|(_, scope)| scope.as_deref());
    let mut files: Vec<_> = with_errors
        .filter(|scope| has_error(scope))
        .flat_map(|scope| &scope.files)
        .copied()
        .collect();
    files.sort_unstable();
    files.dedup();
    for scope in scopes.iter_mut().filter_map(|(_, scope)| scope.as_deref_mut()) {
        if has_error(scope) {
            scope.files.clone_from(&files);
        }
    }
    for (class, scope) in scopes {
        registry.slot(class).ng_module_scope.get_or_init(|| scope);
    }
}

/// Directives or pipes by their class, in the order in which they were added first
/// (`Map<DeclarationNode, DirectiveMeta>`).
#[derive(Default)]
struct Entries<'p> {
    places: FxHashMap<ClassId, usize>,
    entries: Vec<Dependency<'p>>,
}

impl<'p> Entries<'p> {
    fn set(&mut self, dependency: Dependency<'p>) {
        match self.places.entry(dependency.reference.class) {
            Entry::Occupied(place) => {
                self.entries[*place.get()] = dependency;
            }
            Entry::Vacant(place) => {
                place.insert(self.entries.len());
                self.entries.push(dependency);
            }
        }
    }

    fn get(&self, class: ClassId) -> Option<&Dependency<'p>> {
        self.places.get(&class).map(|&place| &self.entries[place])
    }
}

/// The directives and the pipes of a scope while it is made.
#[derive(Default)]
struct Dependencies<'p> {
    directives: Entries<'p>,
    pipes: Entries<'p>,
}

impl<'p> Dependencies<'p> {
    fn add(&mut self, dependency: Dependency<'p>) {
        match dependency.kind {
            DependencyKind::Directive => self.directives.set(dependency),
            DependencyKind::Pipe => self.pipes.set(dependency),
            DependencyKind::NgModule => {}
        }
    }

    /// Adds what an NgModule exports that is known by `owner`.
    fn add_exported(&mut self, scope: &NgModuleScope<'p>, owner: Owner<'p>) {
        for dependency in &scope.exported.dependencies {
            self.add(dependency.known_through(owner));
        }
    }

    fn get(&self, class: ClassId) -> Option<&Dependency<'p>> {
        self.directives.get(class).or_else(|| self.pipes.get(class))
    }

    fn finish(self, is_poisoned: bool) -> ScopeData<'p> {
        let mut dependencies = self.directives.entries;
        dependencies.extend(self.pipes.entries);
        ScopeData { dependencies, is_poisoned }
    }
}

/// Makes the scope of an NgModule. `None` if the class is none.
fn make<'p>(
    registry: &Registry<'p>,
    class: ClassId,
    scopes: &mut dyn Scopes<'p>,
) -> Option<NgModuleScope<'p>> {
    let ng_module = registry.ng_module(class)?;
    Some(if registry.is_in_declaration_file(class) {
        make_foreign(registry, class, ng_module, scopes)
    } else {
        make_local(registry, class, ng_module, scopes)
    })
}

/// The scope of an NgModule of a declaration file (`MetadataDtsModuleScopeResolver.resolve`).
fn make_foreign<'p>(
    registry: &Registry<'p>,
    class: ClassId,
    ng_module: &NgModuleRecord,
    scopes: &mut dyn Scopes<'p>,
) -> NgModuleScope<'p> {
    let exports = &registry.ng_module_lists(class).exports;
    let mut files = exports.files.clone();
    let mut dependencies = Vec::new();
    // Upstream makes this scope once, for the reference that asks first.
    let owner = registry.owner_in_program(class).unwrap_or(Owner::Parent);
    if let Owner::Module { specifier, from } = owner {
        files.extend(registry.owning_module(specifier, from));
    }
    for reference in &exports.references {
        files.push(reference.class.file);
        if let Some(dependency) = registry.dependency(reference.known_through(owner)) {
            dependencies.push(dependency);
            continue;
        }
        // Upstream does not end if this one leads back to the NgModule.
        scopes.find(reference.class, &mut |scope| {
            files.extend_from_slice(&scope.files);
            let exported = scope.exported.dependencies.iter();
            let owner = reference.known_by(owner);
            dependencies.extend(exported.map(|exported| exported.known_through(owner)));
        });
    }
    files.sort_unstable();
    files.dedup();
    let is_poisoned = ng_module.is_poisoned || exports.has_errors;
    NgModuleScope {
        exported: ScopeData { dependencies, is_poisoned },
        files,
        ..NgModuleScope::default()
    }
}

/// The scope of an NgModule of a source file (`LocalModuleScopeRegistry`).
fn make_local<'p>(
    registry: &Registry<'p>,
    class: ClassId,
    ng_module: &'p NgModuleRecord,
    scopes: &mut dyn Scopes<'p>,
) -> NgModuleScope<'p> {
    let lists = registry.ng_module_lists(class);
    let mut errors = ScopeErrors { registry, class, diagnostics: Vec::new() };
    let mut files = Vec::new();
    let mut compilation = Dependencies::default();
    let mut exported = Dependencies::default();
    let mut is_poisoned = registry.has_duplicate_declarations(class);

    // 1) process imports.
    let raw = ng_module.imports.as_ref();
    for import in &lists.imports.references {
        let mut is_import_poisoned = false;
        let found = scopes.find(import.class, &mut |scope| {
            is_import_poisoned = scope.exported.is_poisoned;
            merge_files(&mut files, &scope.files);
            compilation.add_exported(scope, import.owner);
        });
        if found == Found::Nothing {
            // The import wasn't an NgModule. Maybe it's a standalone entity?
            match registry.is_standalone(import.class) {
                Some(true) => {
                    compilation.add_class(registry, registry.by_itself(import));
                }
                Some(false) => {
                    let scope = declaring_scope(registry, import, scopes);
                    errors.not_standalone(import, raw, scope);
                    is_poisoned = true;
                }
                None => {
                    errors.unknown(ListKind::Import, import, raw);
                    is_poisoned = true;
                }
            }
        } else {
            is_poisoned |=
                report(&mut errors, ListKind::Import, import, raw, found, is_import_poisoned);
        }
    }

    // 2) add declarations.
    let raw = ng_module.declarations.as_ref();
    for declaration in &lists.declarations.references {
        match registry.is_standalone(declaration.class) {
            Some(false) => {
                is_poisoned |= registry.is_poisoned(declaration.class);
                compilation.add_class(registry, declaration.clone());
            }
            Some(true) => {
                errors.standalone_declaration(declaration, raw);
                is_poisoned = true;
            }
            None => {
                errors.unknown_declaration(declaration, raw);
                is_poisoned = true;
            }
        }
    }

    // 3) process exports.
    let raw = ng_module.exports.as_ref();
    for export in &lists.exports.references {
        let mut is_export_poisoned = false;
        let found = scopes.find(export.class, &mut |scope| {
            is_export_poisoned = scope.exported.is_poisoned;
            merge_files(&mut files, &scope.files);
            // Unlike what a poisoned NgModule exports that is imported, this is not added.
            if !is_export_poisoned {
                exported.add_exported(scope, export.owner);
            }
        });
        if found != Found::Nothing {
            is_poisoned |=
                report(&mut errors, ListKind::Export, export, raw, found, is_export_poisoned);
        } else if let Some(dependency) = compilation.get(export.class) {
            exported.add(dependency.clone());
        } else {
            match registry.is_standalone(export.class) {
                Some(is_standalone) => errors.unknown_reexport(export, raw, is_standalone),
                None => errors.unknown(ListKind::Export, export, raw),
            }
            is_poisoned = true;
        }
    }

    let exported = exported.finish(is_poisoned);
    if registry.project().options().generates_deep_reexports {
        errors.colliding_reexports(&exported.dependencies);
    }

    let lists = [&lists.declarations, &lists.imports, &lists.exports];
    for list in lists {
        files.extend_from_slice(&list.files);
        files.extend(list.references.iter().map(|reference| reference.class.file));
    }
    files.push(class.file);
    files.sort_unstable();
    files.dedup();
    NgModuleScope {
        compilation: Some(compilation.finish(is_poisoned)),
        exported,
        schemas: &ng_module.schemas,
        diagnostics: errors.diagnostics,
        files,
    }
}

impl<'p> Dependencies<'p> {
    /// Adds a class that is a directive or pipe.
    fn add_class(&mut self, registry: &Registry<'p>, reference: Reference<'p>) {
        if let Some(dependency) = registry.dependency(reference) {
            self.add(dependency);
        }
    }
}

/// Reports an NgModule with an error in `imports` or `exports`, and returns whether it has one.
fn report<'p>(
    errors: &mut ScopeErrors<'_, 'p>,
    kind: ListKind,
    reference: &Reference<'p>,
    list: Option<&'p Expression>,
    found: Found,
    is_poisoned: bool,
) -> bool {
    if found == Found::Cycle {
        errors.cycle(kind, reference);
    } else if is_poisoned {
        errors.transitive(kind, reference, list);
    }
    is_poisoned || found == Found::Cycle
}

/// The NgModule that declares a class which is not standalone.
fn declaring_scope<'p>(
    registry: &Registry<'p>,
    reference: &Reference<'p>,
    scopes: &mut dyn Scopes<'p>,
) -> Option<DeclaredBy> {
    let ng_module = registry.declaring_ng_module(reference.class)?;
    let mut is_exported = false;
    let found = scopes.find(ng_module, &mut |scope| {
        is_exported = scope.exported.has(reference.class);
    });
    (found == Found::Scope).then_some(DeclaredBy { ng_module, is_exported })
}

impl<'p> Dependency<'p> {
    /// See [`Reference::known_through`].
    pub(crate) fn known_through(&self, owner: Owner<'p>) -> Self {
        Self { reference: self.reference.known_through(owner), ..self.clone() }
    }
}

impl<'p> Registry<'p> {
    /// A directive or pipe as a part of a scope. `None` if the class is neither.
    pub(super) fn dependency(&self, reference: Reference<'p>) -> Option<Dependency<'p>> {
        let kind = if self.own_directive(reference.class).is_some() {
            DependencyKind::Directive
        } else if self.pipe(reference.class).is_some() {
            DependencyKind::Pipe
        } else {
            return None;
        };
        Some(Dependency { reference, kind, deferral: Deferral::None })
    }

    /// Calls `ask` for the NgModules whose scopes upstream asks for, in this order: it resolves the
    /// classes in the order of the source files. A component asks for the NgModule that declares it, or
    /// if there is none for those that it imports. `declaring` has the NgModules that declare a class.
    pub(super) fn for_each_asked_ng_module<'d>(
        &self,
        declaring: &dyn Fn(ClassId) -> &'d [ClassId],
        ask: &mut dyn FnMut(ClassId, Owner<'p>),
    ) {
        for class in self.project().sources().iter().flat_map(|&file| self.project().classes(file))
        {
            let component = self.own_directive(class).filter(|own| own.component.is_some());
            if component.is_some() && !self.is_poisoned(class) {
                if let [ng_module] = declaring(class) {
                    ask(*ng_module, Owner::None);
                } else {
                    let imports = self.directive_lists(class).imports.iter();
                    for reference in imports.flat_map(|imports| &imports.references) {
                        if self.is_standalone(reference.class).is_none() {
                            ask(reference.class, reference.owner);
                        }
                    }
                }
            }
            if self.ng_module(class).is_some() {
                ask(class, Owner::None);
            }
        }
    }

    /// Whether a directive, component or pipe is standalone. `None` if the class is none of these.
    pub(super) fn is_standalone(&self, class: ClassId) -> Option<bool> {
        match self.own_directive(class) {
            Some(directive) => Some(directive.is_standalone),
            None => self.pipe(class).map(|pipe| pipe.is_standalone),
        }
    }

    /// The reference that the metadata of a class has: that of a source file is known by itself.
    pub(crate) fn by_itself(&self, reference: &Reference<'p>) -> Reference<'p> {
        if self.is_in_declaration_file(reference.class) {
            reference.clone()
        } else {
            Reference::to(reference.class)
        }
    }
}
