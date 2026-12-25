//! Checks that a library exports what its users see.
//!
//! Ports `ngtsc/entry_point/src/{logic,private_export_checker,reference_graph}.ts`, and
//! `ReferenceGraphAdapter` of `ngtsc/core/src/compiler.ts`.

use oxc_angular_project::ids::ClassId;
use oxc_angular_project::registry::Registry;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::compile::unknown_error;
use crate::diagnostic::{Category, Diagnostic, Location, SourceTexts, ng_error_code};
use crate::errors::code;
use crate::session::Session;

/// `findFlatIndexEntryPoint`: there are two ways for a file to be recognized as the flat module
/// index. Either it is the only file, or it is named `index.ts` and has the shortest path of all
/// such files.
#[expect(clippy::case_sensitive_file_extension_comparisons, reason = "upstream does the same")]
pub fn find_flat_index_entry_point(root_files: &[String]) -> Option<&str> {
    let is_non_declaration_ts_path =
        |file: &&str| (file.ends_with(".ts") || file.ends_with(".tsx")) && !file.ends_with(".d.ts");
    let mut files = root_files.iter().map(String::as_str).filter(is_non_declaration_ts_path);
    let first = files.next()?;
    let Some(second) = files.next() else { return Some(first) };
    [first, second]
        .into_iter()
        .chain(files)
        .filter(|file| file.ends_with("/index.ts"))
        // The last one of the shortest.
        .reduce(|found, file| if file.len() <= found.len() { file } else { found })
}

/// A class of a [`ReferenceGraph`].
#[derive(Clone, Debug)]
struct Node {
    name: String,
    /// The path of its file.
    file: String,
    /// Where its name is, in UTF-16 units.
    start: u32,
    end: u32,
    /// The classes that it makes visible, each once.
    references: Vec<usize>,
}

/// `ReferenceGraph`: which classes of the project a class makes visible to those who import it.
#[derive(Clone, Debug, Default)]
pub struct ReferenceGraph {
    nodes: Vec<Node>,
}

impl ReferenceGraph {
    /// The references of all classes in the sources of a project (`referencesRegistry`).
    pub fn new(registry: &Registry<'_>) -> Self {
        let project = registry.project();
        let mut graph = Self::default();
        let mut indices: FxHashMap<ClassId, usize> = FxHashMap::default();
        for class in project.sources().iter().flat_map(|&file| project.classes(file)) {
            let record = registry.class(class);
            let mut references = Vec::new();
            let directive = record.directive.as_deref();
            if directive.is_some_and(|it| !registry.is_left_out(class, it.is_standalone)) {
                let host_directives = &registry.directive_lists(class).host_directives;
                references.extend(host_directives.iter().flatten().map(|it| it.directive.class));
            }
            if record.ng_module.is_some() && !registry.is_left_out(class, false) {
                let lists = registry.ng_module_lists(class);
                // An error in one of these ends the analysis of the NgModule.
                if ![&lists.declarations, &lists.imports, &lists.exports]
                    .iter()
                    .any(|list| list.has_errors)
                {
                    references.extend(lists.exports.references.iter().map(|it| it.class));
                }
            }
            // Only record local references (not references into .d.ts files).
            references.retain(|class| {
                project.record(class.file).is_some_and(|file| !file.is_declaration_file)
            });
            if references.is_empty() {
                continue;
            }
            let mut seen = FxHashSet::default();
            references.retain(|&class| seen.insert(class));
            let mut index_of = |class: ClassId| {
                *indices.entry(class).or_insert_with(|| {
                    let record = registry.class(class);
                    let place = record.place.0.name;
                    graph.nodes.push(Node {
                        name: record.name.to_string(),
                        file: project.path(class.file).to_string(),
                        start: place.start,
                        end: place.end,
                        references: Vec::new(),
                    });
                    graph.nodes.len() - 1
                })
            };
            let from = index_of(class);
            let references = references.into_iter().map(index_of).collect();
            graph.nodes[from].references = references;
        }
        graph
    }

    /// `transitiveReferencesOf`: adds the classes that `from` makes visible to `all`, in the order
    /// in which they are found.
    fn collect(&self, from: usize, seen: &mut FxHashSet<usize>, all: &mut Vec<usize>) {
        for &to in &self.nodes[from].references {
            if seen.insert(to) {
                all.push(to);
                self.collect(to, seen, all);
            }
        }
    }

    /// `pathFrom`: adds the classes on the way from `source` to `target` to `path`, both included.
    /// Returns whether there is one.
    fn find_path(
        &self,
        source: usize,
        target: usize,
        seen: &mut FxHashSet<usize>,
        path: &mut Vec<usize>,
    ) -> bool {
        if source != target && !seen.insert(source) {
            // The search has already looked through this source before.
            return false;
        }
        path.push(source);
        let is_found = source == target
            || self.nodes[source]
                .references
                .iter()
                .any(|&edge| self.find_path(edge, target, seen, path));
        if !is_found {
            path.pop();
        }
        is_found
    }
}

/// `checkForPrivateExports`: the classes that are visible from exported classes, such as the
/// directives of an exported NgModule, and are not exported by the entry point themselves.
pub fn check_for_private_exports(
    session: &Session,
    entry_point: &str,
    graph: &ReferenceGraph,
) -> Vec<Diagnostic> {
    let Some(file) = session.file(entry_point) else { return Vec::new() };
    let places: FxHashMap<(&str, u32), usize> = graph
        .nodes
        .iter()
        .enumerate()
        .map(|(index, node)| ((node.file.as_str(), node.start), index))
        .collect();
    // Firstly, compute the exports of the entry point. These are all the exported classes. Others
    // than those of the graph do not matter.
    let exported = session.check(&[file], |_, checker, file| {
        let module = file.symbol()?;
        let mut exported = Vec::new();
        for mut symbol in checker.get_exports_of_module_exported(module) {
            if symbol.flags().intersects(tsrs_ast::SymbolFlags::Alias) {
                symbol = checker.get_aliased_symbol(symbol);
            }
            let Some(declaration) = symbol.value_declaration() else { continue };
            let Some(name) = declaration.name() else { continue };
            let Some(file) = tsrs_ast::get_source_file_of_node(name) else { continue };
            let start = tsrs_astnav::get_start_of_node(name, file, false);
            let start = session.source_text(file).utf16(start);
            exported.extend(places.get(&(file.file_name(), start)).copied());
        }
        Some(exported)
    });
    let Some(exported) = exported.into_iter().flatten().next() else {
        return vec![unknown_error(
            "Error: Internal error: failed to get symbol for entrypoint".to_string(),
        )];
    };

    // Next, go through each exported class and expand it to the set of classes it makes visible.
    // For each visible class, verify that it's also exported, and queue an error if it isn't.
    let mut is_exported = vec![false; graph.nodes.len()];
    for &class in &exported {
        is_exported[class] = true;
    }
    let mut is_checked = vec![false; graph.nodes.len()];
    let mut diagnostics = Vec::new();
    for main in exported {
        let mut visible = Vec::new();
        graph.collect(main, &mut FxHashSet::default(), &mut visible);
        for class in visible {
            if std::mem::replace(&mut is_checked[class], true) || is_exported[class] {
                continue;
            }
            // `mainExport` makes `transitiveReference` visible, but `transitiveReference` is not
            // exported from the entrypoint.
            let Node { name, file, start, end, .. } = &graph.nodes[class];
            let mut path = Vec::new();
            graph.find_path(main, class, &mut FxHashSet::default(), &mut path);
            let path: Vec<&str> = path.iter().map(|&it| graph.nodes[it].name.as_str()).collect();
            let path = path.join(" -> ");
            let message = format!(
                "Unsupported private class {name}. This class is visible to consumers via {path}, but is not exported from the top-level library entrypoint."
            );
            diagnostics.push(Diagnostic {
                location: session
                    .file(file)
                    .map(|file| Location::new(&session.source_text(file), *start, end + 1)),
                ..Diagnostic::global(
                    ng_error_code(code::SYMBOL_NOT_EXPORTED),
                    Category::Error,
                    message,
                )
            });
        }
    }
    diagnostics
}
