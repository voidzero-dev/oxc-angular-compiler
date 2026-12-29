//! The scopes of components.
//!
//! Owner: graph. Ported from `@angular/compiler-cli`, `src/ngtsc/scope/src/standalone.ts`,
//! `scope/src/selectorless_scope.ts` and `scope/src/component_scope.ts`, and the part of
//! `scope/src/local.ts` that knows which NgModule declares a class (`declarationToModule`).
//!
//! The NgModule is asked first, so a standalone component that one declares, which is an error, has
//! the scope of the NgModule. The selectorless scope comes before the standalone one.

use oxc_angular_binder::dom_element_schema::SchemaMetadata;

use rustc_hash::FxHashSet;

use super::Registry;
use super::lists::merge_files;
use crate::ids::{ClassId, FileId};
use crate::record::{ComponentRecord, FileRecord, Root, SymbolRef};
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

/// Finds the scope of a component or directive, or that of the NgModule of a pipe, for an error.
pub(super) fn resolve<'p>(registry: &Registry<'p>, class: ClassId) -> Option<ComponentScope<'p>> {
    registry.is_standalone(class)?;
    if let Some(ng_module) = registry.declaring_ng_module(class) {
        return Some(ComponentScope::NgModule(ng_module));
    }
    let directive = registry.own_directive(class)?;
    let component = directive.component.as_deref()?;
    if !directive.is_standalone || registry.is_in_declaration_file(class) {
        return None;
    }
    Some(if component.is_selectorless {
        ComponentScope::Selectorless(selectorless(registry, class, component)?)
    } else {
        ComponentScope::Standalone(standalone(registry, class, component))
    })
}

/// `StandaloneComponentScopeReader.getScopeForComponent`
fn standalone<'p>(
    registry: &Registry<'p>,
    class: ClassId,
    component: &'p ComponentRecord,
) -> StandaloneScope<'p> {
    let lists = registry.directive_lists(class);
    let mut files = vec![class.file];
    let mut is_poisoned = registry.is_poisoned(class);
    // A standalone component always has itself in scope.
    let mut dependencies = Vec::new();
    dependencies.extend(registry.dependency(Reference::to(class)));
    let mut seen = FxHashSet::from_iter([class]);
    if let Some(imports) = &lists.imports {
        merge_files(&mut files, &imports.files);
        for reference in &imports.references {
            if !seen.insert(reference.class) {
                continue;
            }
            merge_files(&mut files, &[reference.class.file]);
            if let Some(dependency) = registry.dependency(reference.clone()) {
                is_poisoned |= registry.is_poisoned(reference.class)
                    || registry.is_standalone(reference.class) != Some(true);
                dependencies.push(dependency);
                continue;
            }
            let Some(scope) = registry.ng_module_scope(reference.class) else {
                // It is no component, directive, pipe or NgModule, which is an error.
                is_poisoned = true;
                continue;
            };
            dependencies.push(Dependency {
                reference: reference.clone(),
                kind: DependencyKind::NgModule,
                deferral: Deferral::None,
            });
            merge_files(&mut files, &scope.files);
            is_poisoned |= scope.exported.is_poisoned;
            for dependency in &scope.exported.dependencies {
                if seen.insert(dependency.reference.class) {
                    dependencies.push(dependency.known_through(reference.owner));
                }
            }
        }
    }

    let mut deferred_dependencies = Vec::new();
    if let Some(imports) = &lists.deferred_imports {
        merge_files(&mut files, &imports.files);
        for (place, reference) in imports.references.iter().enumerate() {
            merge_files(&mut files, &[reference.class.file]);
            let Some(dependency) = registry.dependency(reference.clone()) else { continue };
            is_poisoned |= registry.is_poisoned(reference.class)
                || registry.is_standalone(reference.class) != Some(true);
            let deferral = match &lists.deferred_imports_by_block {
                None => Deferral::AnyBlock,
                Some(blocks) => {
                    let has_it = |places: &[u32]| places.iter().any(|&of| of as usize == place);
                    let blocks = blocks.iter().filter(|(_, places)| has_it(places));
                    Deferral::Blocks(blocks.map(|(name, _)| *name).collect())
                }
            };
            deferred_dependencies.push(Dependency { deferral, ..dependency });
        }
    }
    StandaloneScope {
        dependencies,
        deferred_dependencies,
        schemas: component.schemas.as_deref().unwrap_or_default(),
        is_poisoned,
        files,
    }
}

/// `SelectorlessComponentScopeReader.getScopeForComponent`
fn selectorless<'p>(
    registry: &Registry<'p>,
    class: ClassId,
    component: &'p ComponentRecord,
) -> Option<SelectorlessScope<'p>> {
    let project = registry.project();
    let mut files = vec![class.file];
    let mut is_poisoned = registry.is_poisoned(class);
    let mut dependencies = Vec::new();
    let used = component.local_referenced_symbols.as_deref().unwrap_or_default();
    let mut available: Vec<(&str, Root)> = Vec::new();
    for (name, root) in names(project.record(class.file)?, class.index) {
        if !used.iter().any(|used| used == name) {
            continue;
        }
        // Of two things with a name, the outer one has the place of the inner one (`Map.set`).
        match available.iter_mut().find(|(known, _)| *known == name) {
            Some((_, known)) => *known = root,
            None => available.push((name, root)),
        }
    }
    for (name, root) in available {
        let mut visited = Vec::new();
        let symbol = SymbolRef::new(root);
        let found = project.resolve_class(class.file, &symbol, &mut |file| visited.push(file));
        visited.sort_unstable();
        merge_files(&mut files, &visited);
        let Some(found) = found else { continue };
        if let Some(dependency) = registry.dependency(Reference::to(found)) {
            is_poisoned |=
                dependency.kind == DependencyKind::Directive && registry.is_poisoned(found);
            dependencies.push((name, dependency));
        }
    }
    let schemas = component.schemas.as_deref().unwrap_or_default();
    Some(SelectorlessScope { dependencies, schemas, is_poisoned, files })
}

/// The names that a class of a file can use (`getAvailableIdentifiers`): its imports, where a
/// default import comes after the other names of its declaration, and the classes at the top level.
///
/// Upstream takes the statements of the file in the order of the text, and before them those of the
/// blocks that the class is in. The record does not have where an import is, so here the imports
/// come before the classes, as they do in a file.
fn names(record: &FileRecord, class: u32) -> impl Iterator<Item = (&str, Root)> {
    let blocks = record.classes.get(class as usize).map_or(&[][..], |class| &class.blocks);
    let in_blocks = blocks.iter().flat_map(|block| {
        let classes = (0..).zip(&record.classes);
        classes.filter(move |(_, class)| class.blocks.first() == Some(block))
    });
    let in_blocks = in_blocks.map(|(place, class)| (class.name.as_str(), Root::Class(place)));
    let imports = record.imports.iter().enumerate();
    let (defaults, named): (Vec<_>, Vec<_>) = imports
        .filter(|(_, import)| !import.is_type_only && import.imported.is_some())
        .partition(|(_, import)| import.imported.as_deref() == Some("default"));
    let mut imports = named;
    for default in defaults {
        // A stable place: before the first name of a later module.
        let place = imports.partition_point(|(_, import)| import.module <= default.1.module);
        imports.insert(place, default);
    }
    let imports = imports.into_iter().map(|(place, import)| {
        (
            import.local.as_str(),
            Root::Import(u32::try_from(place).expect("fewer than 2^32 imports")),
        )
    });
    let classes = record.classes.iter().enumerate().filter(|(_, class)| class.is_top_level);
    let classes = classes.map(|(place, class)| {
        (class.name.as_str(), Root::Class(u32::try_from(place).expect("fewer than 2^32 classes")))
    });
    in_blocks.chain(imports).chain(classes)
}
