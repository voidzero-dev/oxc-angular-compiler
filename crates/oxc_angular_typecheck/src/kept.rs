//! What was found in files, for as long as it is still true.
//!
//! The counterpart of the diagnostics that TypeScript's `BuilderProgram` keeps. What the type checker
//! finds in a file is decided by
//!
//! 1. the text of the file;
//! 2. what it can see of other files. It sees those that its imports and references lead to, those
//!    that these [show](Shown) more of, and so on ([`FileGraph`]). What is to be seen of one is its
//!    [shape](crate::shape), and where its imports lead ([`Resolutions`]);
//! 3. what files declare for all files: the globals, and modules that are declared or augmented by
//!    another file ([`declares_for_others`]);
//! 4. the options, for which [`Session::reconfigure`](crate::Session::reconfigure) forgets all;
//! 5. the order of the files. Types of a union are in the order of their declarations, and a message
//!    shows it. So it only matters if there is a message;
//! 6. for errors of an interface with more than one declaration, how the checkers of the TypeScript
//!    compiler would share the files, for which [`Kept::is_never_kept`] says no;
//! 7. for errors that say why a file is in the program, all files that lead to it. These errors are
//!    found without a type checker, for all files at once, and kept as long as files are only
//!    replaced.
//!
//! What a diagnostic says is decided by the same, but it can also point to another file. That is
//! only right for as long as the text there is the same, so it knows these files.
//!
//! None of that is asked for if nothing changed: a file that is checked again gives the same as one
//! that is checked for the first time, but for some cases where the type checker itself depends on
//! the order in which it is asked.

use std::hash::{Hash, Hasher};
use std::sync::{Arc, OnceLock};

use rustc_hash::{FxHashMap, FxHashSet, FxHasher};
use tsrs_ast::{
    Kind, Node, SourceFile, is_external_or_common_js_module, is_json_source_file,
    is_module_declaration, is_module_with_string_literal_name,
};
use tsrs_checker::Program as _;
use tsrs_compiler::Program;
use tsrs_core::tspath::Path;
use tsrs_core::{P, TextPos};

use crate::checker::TemplateDiagnostics;
use crate::diagnostic::{Diagnostic, Location};
use crate::own_errors::are_apart;
use crate::shape::{Shown, is_same_shape};
use crate::source_text::SourceText;

/// "Consider adding an extension", and "Did you mean" with the name of a file that is there. The
/// import does not lead to that file, so its [`Resolutions`] do not tell when it comes or goes.
const MISSING_EXTENSION: i32 = 2834;
const MISSING_EXTENSION_OF: i32 = 2835;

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

/// By the name of a file.
impl Findings for FxHashMap<String, Vec<Diagnostic>> {
    fn diagnostics(&self) -> impl Iterator<Item = &Diagnostic> {
        self.values().flatten()
    }
}

/// Those that can stay when a text changes.
pub trait FindingsMut {
    fn for_each(&mut self, change: impl FnMut(&mut Diagnostic));
}

impl FindingsMut for Vec<Diagnostic> {
    fn for_each(&mut self, change: impl FnMut(&mut Diagnostic)) {
        self.iter_mut().for_each(change);
    }
}

impl FindingsMut for FxHashMap<String, Vec<Diagnostic>> {
    fn for_each(&mut self, change: impl FnMut(&mut Diagnostic)) {
        self.values_mut().flatten().for_each(change);
    }
}

impl Findings for TemplateDiagnostics {
    fn diagnostics(&self) -> impl Iterator<Item = &Diagnostic> {
        self.type_checks.iter().chain(&self.semantics).chain(&self.extended)
    }
}

impl<T: Findings> Found<T> {
    /// `path` gives the path of the file with a name.
    pub fn new(own: Option<&Path>, result: T, path: impl Fn(&str) -> Path) -> Self {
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
        let places = names.into_iter().map(path).filter(|path| Some(path) != own).collect();
        Self { result, places }
    }
}

impl<T: FindingsMut> Found<T> {
    /// Gives the places the texts that their files have now.
    fn renew_texts(&mut self, new_text: impl Fn(&Path) -> Option<Arc<SourceText>>) {
        let texts: FxHashMap<String, Arc<SourceText>> =
            self.places.iter().filter_map(new_text).map(|text| (text.name.clone(), text)).collect();
        if texts.is_empty() {
            return;
        }
        let renew = |location: &mut Location| {
            if let Some(text) = texts.get(&location.file.name) {
                location.file = Arc::clone(text);
            }
        };
        self.result.for_each(|diagnostic| {
            let related = diagnostic.related.iter_mut().filter_map(|it| it.location.as_mut());
            diagnostic.location.iter_mut().chain(related).for_each(renew);
        });
    }
}

/// Where the imports and references of each file lead, as numbers that say whether two are the same.
///
/// It outlives the program that it was made of. The compiler calls its texts `'static`, but they are
/// freed with the program, so nothing here borrows one.
pub type Resolutions = FxHashMap<Path, FileResolutions>;

#[derive(PartialEq, Eq)]
pub struct FileResolutions {
    /// By the specifier of an import, sorted.
    modules: Vec<(Box<str>, u64)>,
    /// All else that decides how the file is read.
    rest: u64,
}

impl FileResolutions {
    /// Whether an import that others can [see something through](Shown) leads elsewhere.
    fn have_other_shown(&self, old: &Self, new: P<SourceFile>, has_same_text: bool) -> bool {
        if self.rest != old.rest {
            return true;
        }
        let known: FxHashMap<&str, u64> =
            old.modules.iter().map(|(name, module)| (&**name, *module)).collect();
        let mut others = self.modules.iter().filter(|(name, module)| {
            // The shape of a file says which of the imports that others see are new.
            known.get(&**name).map_or(has_same_text, |known| known != module)
        });
        let is_gone = has_same_text && self.modules.len() != old.modules.len();
        let Some(first) = others.next() else { return is_gone };
        let shown = Shown::of(new);
        let is_shown = |name: &str| shown.as_ref().is_none_or(|shown| shown.has(name));
        is_gone || is_shown(&first.0) || others.any(|(name, _)| is_shown(name))
    }
}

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
            let module = hash(&|to| {
                key.mode.hash(to);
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
            });
            (Box::from(key.name()), module)
        });
        let mut modules: Vec<_> = modules.collect();
        modules.sort_unstable();
        let references = references.get(path).into_iter().flatten().map(|(key, reference)| {
            hash(&|to| {
                (key.name(), key.mode).hash(to);
                (reference.resolved_file_name, reference.primary).hash(to);
            })
        });
        let own = hash(&|to| program.get_source_file_meta_data(path).hash(to));
        let rest = references.fold(own, u64::wrapping_add);
        (path.clone(), FileResolutions { modules, rest })
    };
    program.get_source_files().iter().map(of).collect()
}

/// The files that lead to each file.
pub struct FileGraph {
    /// By the place of a file in the program, as all that follows.
    places: FxHashMap<Path, usize>,
    /// The places of those that lead to it.
    referrers: Vec<Vec<u32>>,
    /// Those of the files that others can see through it, sorted. It is found when it is asked for,
    /// and forgotten when the file changes.
    shown: Vec<OnceLock<Box<[u32]>>>,
}

/// How a file leads to another one.
struct Way<'n> {
    /// What an import calls the file.
    specifier: Option<&'n str>,
    /// Whether it goes through `node_modules`, also if a link there leads out of it.
    is_of_package: bool,
}

/// Calls something for each file that a file leads to.
fn for_each_target(
    program: &Program,
    file: P<SourceFile>,
    mut found: impl FnMut(Way<'_>, P<SourceFile>),
) {
    let modules = program.get_resolved_modules().get(file.path()).into_iter().flatten();
    let modules = modules.map(|(key, module)| {
        let is_of_package = module.is_external_library_import;
        (Way { specifier: Some(key.name()), is_of_package }, module.resolved_file_name)
    });
    let references = program.get_resolved_type_reference_directives().get(file.path());
    let references = references.into_iter().flatten().map(|(_, reference)| {
        let is_of_package = reference.is_external_library_import;
        (Way { specifier: None, is_of_package }, reference.resolved_file_name)
    });
    for (way, name) in modules.chain(references) {
        if !name.is_empty()
            && let Some(target) = program.get_source_file_for_resolved_module(name)
        {
            found(way, target);
        }
    }
    for reference in file.referenced_files() {
        if let Some(target) = program.get_source_file_from_reference(file, *reference) {
            found(Way { specifier: None, is_of_package: false }, target);
        }
    }
}

/// Whether a file only adds declarations to another one, which is no reason for that one to be in the
/// program.
fn only_augments(program: &Program, file: P<SourceFile>, other: P<SourceFile>) -> bool {
    let augmented = file.module_augmentations();
    if augmented.is_empty() {
        return false;
    }
    let has =
        |names: &[P<Node>], specifier: &str| names.iter().any(|name| name.text() == specifier);
    let mut is_only = true;
    for_each_target(program, file, |way, to| {
        let is_augmented = |name: &str| has(augmented, name) && !has(file.imports(), name);
        is_only &= to.path() != other.path() || way.specifier.is_some_and(is_augmented);
    });
    is_only
}

/// The files that others lead to without a way through `node_modules`, with these. TypeScript takes
/// the rest for those of packages (`isSourceFileFromExternalLibrary`).
pub fn files_without_packages(program: &Program, mut queue: Vec<P<SourceFile>>) -> FxHashSet<Path> {
    let mut reached: FxHashSet<Path> = queue.iter().map(|file| file.path().clone()).collect();
    while let Some(file) = queue.pop() {
        for_each_target(program, file, |way, to| {
            if !way.is_of_package && reached.insert(to.path().clone()) {
                queue.push(to);
            }
        });
    }
    reached
}

impl FileGraph {
    pub fn new(program: &Program) -> Self {
        let files = program.get_source_files();
        let places: FxHashMap<Path, usize> =
            files.iter().enumerate().map(|(place, file)| (file.path().clone(), place)).collect();
        let mut referrers = vec![Vec::new(); files.len()];
        for (&file, from) in files.iter().zip(0..) {
            for_each_target(program, file, |_, to| {
                if let Some(&place) = places.get(to.path())
                    && referrers[place].last() != Some(&from)
                {
                    referrers[place].push(from);
                }
            });
        }
        let shown = files.iter().map(|_| OnceLock::new()).collect();
        Self { places, referrers, shown }
    }

    /// Has to be called with the files that changed since the last call of [`Self::seeing`].
    fn forget<'p>(&mut self, files: impl Iterator<Item = &'p Path>) {
        for path in files {
            if let Some(&place) = self.places.get(path) {
                self.shown[place] = OnceLock::new();
            }
        }
    }

    /// Whether others see something of a file through one that leads to it.
    fn is_shown(&self, program: &Program, place: usize, by: usize) -> bool {
        let shown = self.shown[by].get_or_init(|| {
            let file = program.get_source_files()[by];
            let known = Shown::of(file);
            let mut places = Vec::new();
            for_each_target(program, file, |way, to| {
                let is_shown = match (&known, way.specifier) {
                    (Some(known), Some(specifier)) => known.has(specifier),
                    _ => true,
                };
                if is_shown && let Some(&place) = self.places.get(to.path()) {
                    places.push(u32::try_from(place).expect("a program has fewer files"));
                }
            });
            places.sort_unstable();
            places.into()
        });
        shown.binary_search_by(|it| (*it as usize).cmp(&place)).is_ok()
    }

    /// The files that see something of one of `targets`, with these.
    fn seeing<'p>(
        &self,
        targets: impl Iterator<Item = &'p Path>,
        program: &Program,
    ) -> FxHashSet<Path> {
        let files = program.get_source_files();
        // Whether others can see something of the targets through it.
        let mut is_way = vec![false; files.len()];
        let mut queue: Vec<usize> =
            targets.filter_map(|path| self.places.get(path)).copied().collect();
        let mut seeing: FxHashSet<Path> =
            queue.iter().map(|&place| files[place].path().clone()).collect();
        for &place in &queue {
            is_way[place] = true;
        }
        while let Some(place) = queue.pop() {
            for from in self.referrers[place].iter().map(|&from| from as usize) {
                if is_way[from] {
                    continue;
                }
                seeing.insert(files[from].path().clone());
                if self.is_shown(program, place, from) {
                    is_way[from] = true;
                    queue.push(from);
                }
            }
        }
        seeing
    }

    /// The files that are in the program for another reason than those that `is_skipped` says: they
    /// are `roots`, no other file leads to them, or one of these does.
    pub fn without(
        &self,
        is_skipped: impl Fn(&P<SourceFile>) -> bool,
        roots: &FxHashSet<Path>,
        program: &Program,
    ) -> FxHashSet<Path> {
        let files = program.get_source_files();
        let is_skipped: Vec<bool> = files.iter().map(is_skipped).collect();
        let mut leads_to = vec![Vec::new(); files.len()];
        let mut queue = Vec::new();
        for (to, referrers) in self.referrers.iter().enumerate() {
            let mut has_reason = false;
            for from in referrers.iter().map(|&from| from as usize) {
                if !only_augments(program, files[from], files[to]) {
                    leads_to[from].push(to);
                    has_reason = true;
                }
            }
            if !has_reason || roots.contains(files[to].path()) {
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

/// Whether the text up to the last import or reference is the same in two versions of a file that
/// have the same ones, so that they are at the same places.
fn has_same_references(old: P<SourceFile>, new: P<SourceFile>) -> bool {
    let end = |file: P<SourceFile>| {
        let nodes = file.imports().iter().chain(file.module_augmentations.get());
        let references = [
            file.referenced_files.get(),
            file.type_reference_directives.get(),
            file.lib_reference_directives.get(),
        ];
        nodes
            .map(|node| node.loc().end())
            .chain(references.into_iter().flatten().map(|reference| reference.text_range.end()))
            .filter_map(TextPos::source_offset)
            .max()
            .map_or(0, |end| end as usize)
    };
    let end_of_both = end(old);
    end_of_both == end(new) && old.text().get(..end_of_both) == new.text().get(..end_of_both)
}

/// What is different in a newer program.
struct Differences<'p> {
    /// The files with another text or an import that leads elsewhere, and those that are new or
    /// gone.
    changed: FxHashSet<&'p Path>,
    /// Those that can mean something else to others.
    altered: FxHashSet<&'p Path>,
    /// Whether two files have changed places.
    is_reordered: bool,
    /// The changed files in which an import or a reference can be at another place.
    moved: FxHashSet<&'p Path>,
    /// Whether one of these has comments such as `@ts-ignore`.
    has_directives: bool,
}

impl<'p> Differences<'p> {
    fn of(before: &'p Before, program: &'p Program) -> Self {
        let files = program.get_source_files();
        let mut new = Self {
            changed: FxHashSet::default(),
            altered: FxHashSet::default(),
            is_reordered: false,
            moved: FxHashSet::default(),
            has_directives: false,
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
            let (old_resolutions, resolutions) = (&resolutions[path], &new_resolutions[path]);
            if resolutions != old_resolutions {
                new.changed.insert(path);
                if resolutions.have_other_shown(old_resolutions, file, old.text() == file.text()) {
                    new.altered.insert(path);
                }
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
            if !has_same_references(old, new) {
                self.moved.insert(new.get().path());
                self.has_directives |=
                    [old, new].iter().any(|it| !it.comment_directives.get().is_empty());
            }
            if !is_same_shape(old, new) {
                self.altered.insert(new.get().path());
            }
        }
    }
}

/// What was found in the files of a program.
#[derive(Default)]
pub struct Kept {
    /// `getOptionsDiagnostics`.
    pub options: Option<Found<Vec<Diagnostic>>>,
    /// What [`Session::misplaced_check_files`](crate::Session::misplaced_check_files) finds.
    pub misplaced: Option<Found<FxHashMap<String, Vec<Diagnostic>>>>,
    /// By the name of a file, the errors in it that say why another one is in the program.
    pub inclusion: Option<Found<FxHashMap<String, Vec<Diagnostic>>>>,
    /// What [`own_errors`](crate::own_errors) finds, by the path of the file.
    pub semantic: FxHashMap<Path, Found<Vec<Diagnostic>>>,
    /// By the path of the type-check file, with that of its source.
    pub templates: FxHashMap<Path, (Path, Found<TemplateDiagnostics>)>,
    /// Those of the current program.
    augmented_interfaces: Option<FxHashSet<&'static str>>,
}

impl Kept {
    /// Whether there is nothing that is expensive to find.
    pub fn is_empty(&self) -> bool {
        self.semantic.is_empty() && self.templates.is_empty()
    }

    /// Whether what is found in a file can change though nothing that it sees does.
    ///
    /// tsrs reports what is wrong with the bases of an interface where the TypeScript compiler would,
    /// which checks each of its declarations once for each of its four checkers. Which file has which
    /// checker can change with every edit.
    ///
    /// And in JavaScript the errors that say why a file is in the program are not apart.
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
        let names = self.inclusion.as_ref().map(|found| &found.result);
        is_shared
            || !are_apart(file) && names.is_some_and(|names| names.contains_key(file.file_name()))
    }

    /// Forgets what is not known to be true for a newer program. `graph` is that of the newer one,
    /// and only made if a file means something else to others.
    pub fn update(
        &mut self,
        before: &Before,
        program: &'static Program,
        graph: &mut OnceLock<FileGraph>,
        text: impl Fn(P<SourceFile>) -> Arc<SourceText>,
    ) {
        self.augmented_interfaces = None;
        if self.is_empty() {
            // It does not find out what has changed.
            *self = Self::default();
            graph.take();
            return;
        }
        let Differences { changed, altered, is_reordered, moved, has_directives } =
            Differences::of(before, program);
        let has_changed_places = |places: &[Path]| places.iter().any(|path| changed.contains(path));
        // They say why files are in the program, which is the same if files were only replaced, and
        // point to imports and references. A comment can hide one, whose place is not known then.
        if before.resolutions.is_some() || has_directives {
            self.options = None;
            self.misplaced = None;
            self.inclusion = None;
        } else {
            let is_other = |places: &[Path]| places.iter().any(|path| moved.contains(path));
            self.options.take_if(|found| is_other(&found.places));
            self.misplaced.take_if(|found| is_other(&found.places));
            self.inclusion.take_if(|found| is_other(&found.places));
            let new_text = |path: &Path| {
                changed.contains(path).then(|| program.get_source_file_by_path(path).map(&text))?
            };
            self.options.iter_mut().for_each(|found| found.renew_texts(new_text));
            self.misplaced.iter_mut().for_each(|found| found.renew_texts(new_text));
            self.inclusion.iter_mut().for_each(|found| found.renew_texts(new_text));
        }
        if before.resolutions.is_some() {
            let hint =
                |it: &Diagnostic| matches!(it.code, MISSING_EXTENSION | MISSING_EXTENSION_OF);
            self.semantic.retain(|_, found| !found.result.iter().any(hint));
        }
        if let Some(graph) = graph.get_mut() {
            graph.forget(changed.iter().copied());
        }
        let files = program.get_source_files();
        let mut reached = FxHashSet::default();
        if !altered.is_empty() || is_reordered {
            // A way to an altered file that is not there any more begins with a part that is, and
            // that ends at a file that is altered too. So the ways of the newer program are enough.
            let graph = graph.get_or_init(|| FileGraph::new(program));
            reached = graph.seeing(altered.iter().copied(), program);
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
    }
}

impl<T: Findings> Found<T> {
    fn is_any(&self) -> bool {
        self.result.diagnostics().next().is_some()
    }
}
