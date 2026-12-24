//! What was found in files, for as long as it is still true.
//!
//! The counterpart of the diagnostics that TypeScript's `BuilderProgram` keeps. What the type checker
//! finds in a file is decided by
//!
//! 1. the text of the file;
//! 2. what it can see of other files. It sees those that its imports and references lead to, that
//!    theirs lead to, and so on ([`FileGraph`]). What is to be seen of one is its
//!    [shape](crate::shape), and where its imports lead ([`Resolutions`]);
//! 3. what files declare for all files: the globals, and modules that are declared or augmented by
//!    another file ([`declares_for_others`]);
//! 4. the options, for which [`Session::reconfigure`](crate::Session::reconfigure) forgets all;
//! 5. the order of the files. Types of a union are in the order of their declarations, and a message
//!    shows it. So it only matters if there is a message;
//! 6. for errors of an interface with more than one declaration, how the checkers of the TypeScript
//!    compiler would share the files, for which [`Kept::is_never_kept`] says no.
//!
//! What a diagnostic says is decided by the same, but it can also point to another file. That is
//! only right for as long as the text there is the same, so it knows these files.
//!
//! None of that is asked for if nothing changed: a file that is checked again gives the same as one
//! that is checked for the first time, but for some cases where the type checker itself depends on
//! the order in which it is asked.

use std::hash::{Hash, Hasher};
use std::sync::OnceLock;

use rustc_hash::{FxHashMap, FxHashSet, FxHasher};
use tsrs_ast::{
    Kind, Node, SourceFile, is_external_or_common_js_module, is_json_source_file,
    is_module_declaration, is_module_with_string_literal_name,
};
use tsrs_checker::Program as _;
use tsrs_compiler::Program;
use tsrs_core::P;
use tsrs_core::tspath::Path;

use crate::checker::TemplateDiagnostics;
use crate::diagnostic::Diagnostic;
use crate::shape::is_same_shape;

/// What was found in a file.
#[derive(Debug)]
pub struct Found<T> {
    pub result: T,
    /// The other files that it points to.
    places: Box<[Path]>,
}

/// What a file contributes to a [`Found`].
pub trait Findings {
    fn diagnostics(&self) -> impl Iterator<Item = &Diagnostic>;
}

impl Findings for Vec<Diagnostic> {
    fn diagnostics(&self) -> impl Iterator<Item = &Diagnostic> {
        self.iter()
    }
}

impl Findings for TemplateDiagnostics {
    fn diagnostics(&self) -> impl Iterator<Item = &Diagnostic> {
        self.type_checks.iter().chain(&self.semantics).chain(&self.extended)
    }
}

impl<T: Findings> Found<T> {
    /// `path` gives the path of the file with a name.
    pub fn new(own: &Path, result: T, path: impl Fn(&str) -> Path) -> Self {
        let mut names: Vec<&str> = result
            .diagnostics()
            .flat_map(|it| {
                let related = it.related.iter().filter_map(|related| related.location.as_ref());
                it.location.iter().chain(related)
            })
            .map(|location| location.file.name.as_str())
            .collect();
        names.sort_unstable();
        names.dedup();
        let places = names.into_iter().map(path).filter(|path| path != own).collect();
        Self { result, places }
    }
}

/// Where the imports and references of each file lead, as one number for each file.
pub type Resolutions = FxHashMap<Path, u64>;

pub fn resolutions_of(program: &Program) -> Resolutions {
    let modules = program.get_resolved_modules();
    let references = program.get_resolved_type_reference_directives();
    let of = |file: &P<SourceFile>| {
        let path = file.path();
        let hash = |value: &dyn Fn(&mut FxHasher)| {
            let mut hasher = FxHasher::default();
            value(&mut hasher);
            hasher.finish()
        };
        // Their order is that of a map.
        let modules = modules.get(path).into_iter().flatten().map(|(key, module)| {
            hash(&|to| {
                (key.name(), key.mode).hash(to);
                (module.resolved_file_name, module.extension()).hash(to);
                module.is_external_library_import.hash(to);
                module.resolved_using_ts_extension.hash(to);
                module.resolved_using_extra_extensions.hash(to);
                (module.original_path, module.alternate_result).hash(to);
                (module.package_id.name, module.package_id.sub_module_name).hash(to);
                (module.package_id.version, module.package_id.peer_dependencies).hash(to);
                for diagnostic in module.resolution_diagnostics {
                    (diagnostic.code(), diagnostic.message_args()).hash(to);
                }
            })
        });
        let references = references.get(path).into_iter().flatten().map(|(key, reference)| {
            hash(&|to| {
                (key.name(), key.mode).hash(to);
                (reference.resolved_file_name, reference.primary).hash(to);
            })
        });
        let own = hash(&|to| program.get_source_file_meta_data(path).hash(to));
        (path.clone(), modules.chain(references).fold(own, u64::wrapping_add))
    };
    program.get_source_files().iter().map(of).collect()
}

/// The files that lead to each file.
pub struct FileGraph {
    places: FxHashMap<Path, usize>,
    /// By the place of a file in the program: the places of those that lead to it.
    referrers: Vec<Vec<u32>>,
}

impl FileGraph {
    pub fn new(program: &Program) -> Self {
        let files = program.get_source_files();
        let places: FxHashMap<Path, usize> =
            files.iter().enumerate().map(|(place, file)| (file.path().clone(), place)).collect();
        let mut referrers = vec![Vec::new(); files.len()];
        for (&file, from) in files.iter().zip(0..) {
            let modules = program.get_resolved_modules().get(file.path()).into_iter().flatten();
            let references =
                program.get_resolved_type_reference_directives().get(file.path()).into_iter();
            let names = modules
                .map(|(_, module)| module.resolved_file_name)
                .chain(references.flatten().map(|(_, reference)| reference.resolved_file_name));
            let named = names
                .filter(|name| !name.is_empty())
                .filter_map(|name| program.get_source_file_for_resolved_module(name));
            let referenced = file
                .referenced_files()
                .iter()
                .filter_map(|reference| program.get_source_file_from_reference(file, *reference));
            for to in named.chain(referenced) {
                if let Some(&place) = places.get(to.path())
                    && referrers[place].last() != Some(&from)
                {
                    referrers[place].push(from);
                }
            }
        }
        Self { places, referrers }
    }

    /// The files that lead to one of `targets`, with these.
    pub fn reaching<'p>(
        &self,
        targets: impl Iterator<Item = &'p Path>,
        files: &[P<SourceFile>],
    ) -> FxHashSet<Path> {
        let mut is_reached = vec![false; self.referrers.len()];
        let mut queue: Vec<usize> =
            targets.filter_map(|path| self.places.get(path)).copied().collect();
        let mut reached = FxHashSet::default();
        while let Some(place) = queue.pop() {
            if !std::mem::replace(&mut is_reached[place], true) {
                reached.insert(files[place].path().clone());
                queue.extend(self.referrers[place].iter().map(|&from| from as usize));
            }
        }
        reached
    }

    /// The files that are in the program for another reason than those that `is_skipped` says: they
    /// are `roots`, no other file leads to them, or one of these does.
    pub fn without(
        &self,
        is_skipped: impl Fn(&P<SourceFile>) -> bool,
        roots: &FxHashSet<Path>,
        files: &[P<SourceFile>],
    ) -> FxHashSet<Path> {
        let is_skipped: Vec<bool> = files.iter().map(is_skipped).collect();
        let mut leads_to = vec![Vec::new(); files.len()];
        let mut queue = Vec::new();
        for (to, referrers) in self.referrers.iter().enumerate() {
            for &from in referrers {
                leads_to[from as usize].push(to);
            }
            if referrers.is_empty() || roots.contains(files[to].path()) {
                queue.push(to);
            }
        }
        let mut reached = FxHashSet::default();
        while let Some(place) = queue.pop() {
            if !is_skipped[place] && reached.insert(files[place].path().clone()) {
                queue.extend(&leads_to[place]);
            }
        }
        reached
    }
}

/// Whether a file can be seen by files that do not lead to it.
fn declares_for_others(file: P<SourceFile>) -> bool {
    if is_json_source_file(file) {
        return false;
    }
    let is_module = is_external_or_common_js_module(file);
    let exports_global = |statement: &P<Node>| statement.kind() == Kind::NamespaceExportDeclaration;
    !is_module
        || !file.module_augmentations().is_empty()
        || file.is_declaration_file() && file.statements().nodes().iter().any(exports_global)
}

/// The interfaces in a list of statements, and in the modules among them.
fn interfaces(statements: &[P<Node>], found: &mut impl FnMut(&'static str)) {
    for &statement in statements {
        if statement.kind() == Kind::InterfaceDeclaration {
            found(statement.name().map_or("", |name| name.text()));
        } else if is_module_declaration(statement) {
            interfaces_in(statement, found);
        }
    }
}

fn interfaces_in(module: P<Node>, found: &mut impl FnMut(&'static str)) {
    let body = module.as_module_declaration().body();
    if let Some(body) = body.filter(|body| body.can_have_statements()) {
        interfaces(body.statements(), found);
    }
}

/// The names of interfaces that files add to modules. That one of a module is among them is
/// the only way in which it can have a declaration in another file.
fn augmented_interfaces(files: &[P<SourceFile>]) -> FxHashSet<&'static str> {
    let mut names = FxHashSet::default();
    for &file in files.iter().filter(|&&file| declares_for_others(file)) {
        let modules = file.statements().nodes().iter().copied();
        for module in modules.filter(|&it| is_module_with_string_literal_name(it)) {
            interfaces_in(module, &mut |name| {
                names.insert(name);
            });
        }
    }
    names
}

/// A program as far as something has to be known of it when there is a newer one.
pub struct Before {
    files: Vec<P<SourceFile>>,
    /// Those of [`resolutions_of`]. `None` as long as files were only replaced: these lead where
    /// they did.
    resolutions: Option<Resolutions>,
}

impl Before {
    pub fn new(program: &Program) -> Self {
        Self { files: program.get_source_files().to_vec(), resolutions: None }
    }

    /// Has to be called before a program is made that is not one with a replaced file.
    pub fn keep_resolutions(&mut self, program: &Program) {
        self.resolutions.get_or_insert_with(|| resolutions_of(program));
    }

    /// The files, whose memory has to stay until [`Kept::update`] has compared them.
    pub fn files(&self) -> &[P<SourceFile>] {
        &self.files
    }
}

/// What is different in a newer program.
struct Differences<'p> {
    /// The files with another text, and those that are new or gone.
    changed: FxHashSet<&'p Path>,
    /// Those that can mean something else to others.
    altered: FxHashSet<&'p Path>,
    /// Whether two files have changed places.
    is_reordered: bool,
}

impl<'p> Differences<'p> {
    fn of(before: &'p Before, program: &'p Program) -> Self {
        let files = program.get_source_files();
        let mut new = Self {
            changed: FxHashSet::default(),
            altered: FxHashSet::default(),
            is_reordered: false,
        };
        let Some(resolutions) = &before.resolutions else {
            before.files.iter().zip(files).for_each(|(&old, &file)| new.compare(old, file));
            return new;
        };
        let mut old: FxHashMap<&Path, (usize, P<SourceFile>)> = before
            .files
            .iter()
            .enumerate()
            .map(|(place, &file)| (file.get().path(), (place, file)))
            .collect();
        let new_resolutions = resolutions_of(program);
        let mut last = 0;
        let mut added = Vec::new();
        for &file in files {
            let path = file.get().path();
            let Some((place, old)) = old.remove(path) else {
                added.push(path);
                continue;
            };
            new.compare(old, file);
            new.is_reordered |= place < last;
            last = place;
            if resolutions.get(path) != new_resolutions.get(path) {
                new.altered.insert(path);
            }
        }
        for path in added.into_iter().chain(old.into_keys()) {
            new.changed.insert(path);
            new.altered.insert(path);
        }
        new
    }

    /// Compares two parses of the file at one path.
    fn compare(&mut self, old: P<SourceFile>, new: P<SourceFile>) {
        if old != new {
            self.changed.insert(new.get().path());
            if !is_same_shape(old, new) {
                self.altered.insert(new.get().path());
            }
        }
    }
}

/// What was found in the files of a program.
#[derive(Default)]
pub struct Kept {
    /// `getSemanticDiagnostics` by the path of the file.
    pub semantic: FxHashMap<Path, Found<Vec<Diagnostic>>>,
    /// By the path of the type-check file, with that of its source.
    pub templates: FxHashMap<Path, (Path, Found<TemplateDiagnostics>)>,
    /// Those of the current program.
    augmented_interfaces: Option<FxHashSet<&'static str>>,
}

impl Kept {
    pub fn is_empty(&self) -> bool {
        self.semantic.is_empty() && self.templates.is_empty()
    }

    /// Whether what is found in a file can change though nothing that it sees does.
    ///
    /// tsrs reports what is wrong with the bases of an interface where the TypeScript compiler would,
    /// which checks each of its declarations once for each of its four checkers. Which file has which
    /// checker can change with every edit.
    ///
    /// And why a file is in the program depends on all others.
    pub fn is_never_kept(&mut self, program: &'static Program, file: P<SourceFile>) -> bool {
        let names = self
            .augmented_interfaces
            .get_or_insert_with(|| augmented_interfaces(program.get_source_files()));
        let mut is_shared = false;
        // A global one can have more declarations in any file.
        let is_global = declares_for_others(file);
        if is_global || !names.is_empty() {
            interfaces(file.statements().nodes(), &mut |name| {
                is_shared |= is_global || names.contains(name);
            });
        }
        is_shared || !program.get_include_processor_diagnostics(file).is_empty()
    }

    /// Forgets what is not known to be true for a newer program. `graph` is that of the newer one,
    /// and only made if a file means something else to others.
    pub fn update(
        &mut self,
        before: &Before,
        program: &'static Program,
        graph: &OnceLock<FileGraph>,
    ) {
        self.augmented_interfaces = None;
        if self.is_empty() {
            return;
        }
        let Differences { changed, altered, is_reordered } = Differences::of(before, program);
        let files = program.get_source_files();
        let mut reached = FxHashSet::default();
        if !altered.is_empty() || is_reordered {
            // A way to a changed file that is not there any more begins with a part that is, and
            // that ends at a file that has changed too. So the ways of the newer program are enough.
            let graph = graph.get_or_init(|| FileGraph::new(program));
            reached = graph.reaching(altered.iter().copied(), files);
            let declaring = |files: &[P<SourceFile>]| -> Vec<Path> {
                let files = files.iter().filter(|&&file| declares_for_others(file));
                files.map(|file| file.path().clone()).collect()
            };
            let (old, new) = (declaring(&before.files), declaring(files));
            // What they declare can also be made of what they see.
            if old != new || new.iter().any(|path| reached.contains(path)) {
                self.semantic.clear();
                self.templates.clear();
                return;
            }
        }
        if changed.is_empty() && altered.is_empty() && !is_reordered {
            return;
        }
        let is_seen = |path: &Path| changed.contains(path) || reached.contains(path);
        let has_changed_places = |places: &[Path]| places.iter().any(|path| changed.contains(path));
        self.semantic.retain(|path, found| {
            let is_other = is_seen(path)
                || has_changed_places(&found.places)
                || is_reordered && found.is_any();
            !is_other
        });
        self.templates.retain(|path, (source, found)| {
            let is_other = is_seen(path)
                || is_seen(source)
                || has_changed_places(&found.places)
                || is_reordered && found.is_any();
            !is_other
        });
        if before.resolutions.is_some() {
            let has_reasons = |path: &Path| {
                let file = program.get_source_file_by_path(path);
                file.is_none_or(|it| !program.get_include_processor_diagnostics(it).is_empty())
            };
            self.semantic.retain(|path, _| !has_reasons(path));
        }
    }
}

impl<T: Findings> Found<T> {
    fn is_any(&self) -> bool {
        self.result.diagnostics().next().is_some()
    }
}
