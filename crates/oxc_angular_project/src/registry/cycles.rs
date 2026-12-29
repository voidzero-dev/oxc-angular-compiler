//! The cycles of imports that compiling a component would make.
//!
//! Ported from `@angular/compiler-cli`, `src/ngtsc/cycles/src/{imports,analyzer}.ts` and
//! `annotations/component/src/handler.ts` (`handleDependencyCycles`). ngtsc does not make a cycle:
//! the file of the NgModule then sets what the component uses. A library cannot be compiled like
//! that (`compilationMode: 'partial'`), so it is an error there.

use rustc_hash::FxHashSet;

use super::errors::ClassKind;
use super::{EmitInto, Emitted, ImportFlags, Registry};
use crate::diagnostics::{Diagnostic, RelatedInformation};
use crate::ids::{ClassId, FileId};
use crate::reference::{Owner, Reference};

const IMPORT_CYCLE_DETECTED: u32 = 3003;

/// An import that the compiled file of a component needs for something that its template uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NeededImport {
    /// The directive or pipe, or an NgModule that a standalone component imports.
    class: ClassId,
    /// The file that it is imported from.
    file: FileId,
}

/// The import graph of the program, with the imports that the compiled files of components add, and
/// the answers of upstream's `CycleAnalyzer`.
///
/// The answers are not always right. While upstream looks at a file, it takes it for one that leads
/// to no cycle. If another file is only seen from there, it keeps an answer that was made from this.
/// Which files are in an error thus depends on the order of the questions, and that is the one of
/// upstream here.
struct CycleAnalyzer<'r, 'p> {
    registry: &'r Registry<'p>,
    /// By the id of the file.
    files: Vec<FileNode>,
    /// The file for which the current answers are.
    from: Option<FileId>,
    /// How often the answers have been thrown away.
    round: u32,
}

/// A file in the import graph.
#[derive(Clone, Default)]
struct FileNode {
    /// What it imports, once that is known.
    imports: Option<Vec<FileId>>,
    /// Whether an import of it makes a cycle, and the round in which that was found.
    answer: (u32, bool),
}

impl<'r, 'p> CycleAnalyzer<'r, 'p> {
    fn new(registry: &'r Registry<'p>) -> Self {
        Self { registry, files: Vec::new(), from: None, round: 0 }
    }

    fn node(&mut self, file: FileId) -> &mut FileNode {
        let place = file.0 as usize;
        if place >= self.files.len() {
            self.files.resize(place + 1, FileNode::default());
        }
        &mut self.files[place]
    }

    /// `ImportGraph.importsOf`
    fn imports_of(&mut self, file: FileId) -> &mut Vec<FileId> {
        let registry = self.registry;
        self.node(file).imports.get_or_insert_with(|| scan_imports(registry, file))
    }

    /// `ImportGraph.findPath`: the shortest way from a file to another one.
    fn find_path(&mut self, start: FileId, end: FileId) -> Option<Vec<FileId>> {
        // Each file with the place of the one that it was found from.
        let mut found = vec![(start, 0)];
        let mut known = FxHashSet::from_iter([start]);
        let mut place = 0;
        while let Some(&(current, _)) = found.get(place) {
            if current == end {
                let mut path = vec![end];
                while place > 0 {
                    place = found[place].1;
                    path.push(found[place].0);
                }
                path.reverse();
                return Some(path);
            }
            let imports = self.imports_of(current).iter();
            found.extend(imports.filter(|file| known.insert(**file)).map(|file| (*file, place)));
            place += 1;
        }
        None
    }

    /// `CycleAnalyzer.wouldCreateCycle`: whether `from` can be reached from a file, so that an import
    /// of it makes a cycle.
    fn would_create_cycle(&mut self, from: FileId, file: FileId) -> bool {
        // The answers are kept for the next component, if nothing was added to the graph.
        if self.from != Some(from) {
            self.from = Some(from);
            self.round += 1;
        }
        let round = self.round;
        // The files on the way, and how many of its imports each has asked.
        let mut path: Vec<(FileId, usize)> = Vec::new();
        let mut file = file;
        loop {
            let node = self.node(file);
            let is_known = node.answer.0 == round;
            if file == from || is_known && node.answer.1 {
                path.iter().for_each(|&(file, _)| self.node(file).answer = (round, true));
                return true;
            }
            if !is_known {
                node.answer = (round, false);
                path.push((file, 0));
            }
            file = loop {
                let Some((importer, asked)) = path.last_mut() else { return false };
                if let Some(&imported) = self.imports_of(*importer).get(*asked) {
                    *asked += 1;
                    break imported;
                }
                path.pop();
            };
        }
    }

    /// `CycleAnalyzer.recordSyntheticImport`
    fn record_import(&mut self, from: FileId, file: FileId) {
        self.from = None;
        let record = self.registry.project().record(file);
        let is_source = record.is_some_and(|record| !record.is_declaration_file);
        let imports = self.imports_of(from);
        if is_source && !imports.contains(&file) {
            imports.push(file);
        }
    }
}

/// The source files that a file imports, but for its types.
fn scan_imports(registry: &Registry<'_>, file: FileId) -> Vec<FileId> {
    let project = registry.project();
    let Some(record) = project.record(file) else { return Vec::new() };
    let mut seen = FxHashSet::default();
    let modules = record.loaded_modules.iter();
    modules
        .filter_map(|&module| project.module(file, module))
        .filter(|&imported| {
            let record = project.record(imported);
            record.is_some_and(|record| record.is_module && !record.is_declaration_file)
        })
        .filter(|&imported| seen.insert(imported))
        .collect()
}

impl<'p> Registry<'p> {
    /// The imports that the compiled file of a component needs for what its template uses outside of
    /// `@defer` blocks, of which `is_used` knows. The file of a standalone component has imported
    /// all of it already, but not always from the file that the compiled one imports it from.
    pub fn needed_imports(
        &self,
        component: ClassId,
        is_used: &dyn Fn(ClassId) -> bool,
    ) -> Vec<NeededImport> {
        self.used_dependencies(component, is_used)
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
        let mut analyzer = CycleAnalyzer::new(self);
        let mut errors = Vec::new();
        for (component, needed) in components {
            let from = component.file;
            let mut related = Vec::new();
            // Upstream does not ask for a standalone component.
            let asks = self.own_directive(component).is_some_and(|own| !own.is_standalone);
            for import in needed.iter().filter(|_| asks) {
                if !analyzer.would_create_cycle(from, import.file) {
                    continue;
                }
                let Some(kind) = ClassKind::of(self, import.class) else { continue };
                let path = analyzer.find_path(import.file, from).into_iter().flatten();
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
                needed.iter().for_each(|import| analyzer.record_import(from, import.file));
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
