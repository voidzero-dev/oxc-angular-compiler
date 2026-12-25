//! The cycles of imports that compiling a component would make.
//!
//! Ported from `@angular/compiler-cli`, `src/ngtsc/cycles/src/{imports,analyzer}.ts` and
//! `annotations/component/src/handler.ts` (`handleDependencyCycles`). ngtsc does not make a cycle:
//! the file of the NgModule then sets what the component uses. A library cannot be compiled like
//! that (`compilationMode: 'partial'`), so it is an error there.

use rustc_hash::{FxHashMap, FxHashSet};

use super::errors::ClassKind;
use super::{ComponentScope, EmitInto, Emitted, ImportFlags, Registry};
use crate::diagnostics::{Diagnostic, RelatedInformation};
use crate::ids::{ClassId, FileId};
use crate::reference::{Owner, Reference};

const IMPORT_CYCLE_DETECTED: u32 = 3003;

/// An import that the compiled file of a component needs for something that its template uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NeededImport {
    /// The directive or pipe.
    class: ClassId,
    /// The file that it is imported from.
    file: FileId,
}

/// The import graph of the program, with the imports that the compiled files of components add.
struct ImportGraph<'r, 'p> {
    registry: &'r Registry<'p>,
    imports: FxHashMap<FileId, Vec<FileId>>,
}

impl ImportGraph<'_, '_> {
    /// `ImportGraph.importsOf`
    fn imports_of(&mut self, file: FileId) -> &mut Vec<FileId> {
        let registry = self.registry;
        self.imports.entry(file).or_insert_with(|| scan_imports(registry, file))
    }

    /// `ImportGraph.findPath`: the shortest way from a file to another one.
    fn find_path(&mut self, start: FileId, end: FileId) -> Option<Vec<FileId>> {
        let mut parents = FxHashMap::default();
        let mut level = vec![start];
        while !level.is_empty() {
            let mut next = Vec::new();
            for current in level {
                if current == end {
                    let mut path = vec![end];
                    while let Some(&parent) = path.last().and_then(|file| parents.get(file)) {
                        path.push(parent);
                    }
                    path.reverse();
                    return Some(path);
                }
                for &imported in &*self.imports_of(current) {
                    if imported != start && !parents.contains_key(&imported) {
                        parents.insert(imported, current);
                        next.push(imported);
                    }
                }
            }
            level = next;
        }
        None
    }
}

/// The source files that a file imports, but for its types.
fn scan_imports(registry: &Registry<'_>, file: FileId) -> Vec<FileId> {
    let project = registry.project();
    let Some(record) = project.record(file) else { return Vec::new() };
    let mut seen = FxHashSet::default();
    (0..)
        .zip(&record.modules)
        .filter(|&(module, _)| {
            let mut bindings = record.imports.iter().filter(|import| import.module == module);
            let is_exported = || record.exports_from(module);
            // Without a name it is imported for its side effects.
            match bindings.next() {
                None => true,
                Some(first) => {
                    !first.is_type_only || bindings.any(|it| !it.is_type_only) || is_exported()
                }
            }
        })
        .filter_map(|(module, _)| project.module(file, module))
        .filter(|&imported| {
            let record = project.record(imported);
            record.is_some_and(|record| record.is_module && !record.is_declaration_file)
        })
        .filter(|&imported| seen.insert(imported))
        .collect()
}

impl<'p> Registry<'p> {
    /// The imports that the compiled file of a component needs for what its template uses outside of
    /// `@defer` blocks, of which `is_used` knows. None for a standalone component: its file has
    /// imported all of it already.
    pub fn needed_imports(
        &self,
        component: ClassId,
        is_used: &dyn Fn(ClassId) -> bool,
    ) -> Vec<NeededImport> {
        let Some(ComponentScope::NgModule(ng_module)) = self.component_scope(component) else {
            return Vec::new();
        };
        let scope = self.ng_module_scope(*ng_module).and_then(|scope| scope.compilation.as_ref());
        let dependencies = scope.into_iter().flat_map(|scope| &scope.dependencies);
        dependencies
            .filter(|dependency| {
                let class = dependency.reference.class;
                class != component && is_used(class)
            })
            .filter_map(|dependency| self.needed_import(component.file, &dependency.reference))
            .collect()
    }

    fn needed_import(&self, from: FileId, reference: &Reference<'p>) -> Option<NeededImport> {
        let flags = ImportFlags::default();
        let emitted = self.emit_class(reference, EmitInto::SourceFile(from), flags).ok()?;
        if matches!(emitted, Emitted::Local(_)) {
            return None;
        }
        let class = reference.class;
        let file = match reference.owner {
            Owner::Module { specifier, from } => self.owning_module(specifier, from)?,
            _ => class.file,
        };
        Some(NeededImport { class, file })
    }

    /// The errors of the components whose compiled files would make a cycle of imports. Each comes
    /// with the imports that it needs, in the order of the program: a component that can be compiled
    /// has its imports when the next one is looked at.
    pub fn import_cycles<'i>(
        &self,
        components: impl IntoIterator<Item = (ClassId, &'i [NeededImport])>,
    ) -> Vec<(ClassId, Diagnostic)> {
        let mut graph = ImportGraph { registry: self, imports: FxHashMap::default() };
        let mut errors = Vec::new();
        for (component, needed) in components {
            let from = component.file;
            let mut related = Vec::new();
            for import in needed {
                let Some(path) = graph.find_path(import.file, from) else { continue };
                let Some(kind) = ClassKind::of(self, import.class) else { continue };
                let path = std::iter::once(from).chain(path);
                let path: Vec<_> = path.map(|file| self.project().path(file)).collect();
                let record = self.class(import.class);
                let related_information = RelatedInformation {
                    file: import.class.file,
                    range: record.place.0.class,
                    message: format!(
                        "The {} '{}' is used in the template but importing it would create a cycle: {}",
                        kind.name(),
                        record.name,
                        path.join(" -> "),
                    ),
                };
                related.push((kind == ClassKind::Pipe, related_information));
            }
            if related.is_empty() {
                for import in needed {
                    let is_source =
                        |record: &crate::record::FileRecord| !record.is_declaration_file;
                    let imports = graph.imports_of(from);
                    if self.project().record(import.file).is_some_and(is_source)
                        && !imports.contains(&import.file)
                    {
                        imports.push(import.file);
                    }
                }
                continue;
            }
            related.sort_by_key(|&(is_pipe, _)| is_pipe);
            let message = "One or more import cycles would need to be created to compile this component, which is not supported by the current compiler configuration.";
            errors.push((
                component,
                Diagnostic {
                    code: IMPORT_CYCLE_DETECTED,
                    is_warning: false,
                    file: from,
                    range: self.class(component).place.0.class,
                    message: message.to_owned(),
                    related: related.into_iter().map(|(_, related)| related).collect(),
                },
            ));
        }
        errors
    }
}
