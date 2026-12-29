//! Checks a project as `ngc --noEmit` does, from its tsconfig to all that is reported.
//!
//! Ports `performCompilation` of `compiler-cli/src/perform_compile.ts`, and of `NgtscProgram`
//! (`ngtsc/program.ts`) and `NgCompiler` (`ngtsc/core/src/compiler.ts`) the order of the steps.
//!
//! ngtsc makes a program, analyzes its classes with the type checker of that program, and makes a
//! second program with the type-check files. Here `oxc_angular_project` analyzes the classes without
//! a type checker, so only the second program is ever checked.

use std::borrow::Cow;
use std::cell::{OnceCell, RefCell};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use oxc_angular_compiler::AngularVersion;
use oxc_angular_project::host::{AmbientModule, GlobalName, GlobalValue, Host};
use oxc_angular_project::ids::FileId;
use oxc_angular_project::options::Options as ProjectOptions;
use oxc_angular_project::project::{FileChanges, Project};
use oxc_angular_project::registry::Registry;
use oxc_angular_project::scope::TypeCheckScopes;
use oxc_angular_project::sources::resources::resources;
use oxc_angular_tcb::ngtsc::context::InliningMode;
use oxc_angular_tcb::ngtsc::project::CheckOptions;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use tsrs_core::collections::SyncMap;
use tsrs_core::{CompilerOptions, Tristate};
use tsrs_vfs::{Entries, FS};

use crate::compile::{Compilation, Stages};
use crate::config::{Config, NgCompilerOptions};
use crate::config_files::ConfigFiles;
use crate::diagnostic::Diagnostic;
use crate::entry_point::ReferenceGraph;
use crate::extended::ExtendedTemplateChecker;
use crate::format::{FormatHost, exit_code};
use crate::host::ProgramHost;
use crate::library::LibraryFs;
use crate::links::Links;
use crate::overlay::{Overlay, split, trimmed};
use crate::project::{Affected, CheckFileChanges, Checks};
use crate::session::{ProgramChanges, Session, on_workers};
use crate::used_files::UsedFiles;

/// What decides how a project is checked, besides its tsconfig.
#[derive(Clone, Debug, Default)]
pub struct DriverOptions {
    /// The number of type checkers, which work at the same time; `None` lets tsrs decide.
    pub checkers: Option<usize>,
    /// The version of Angular, if the tsconfig does not have it as `_angularCoreVersion`, which the
    /// Angular CLI sets. `None` is the newest.
    pub angular_version: Option<AngularVersion>,
    /// Takes a stylesheet that is not there as an empty one, for a project whose build makes them.
    pub allow_missing_styles: bool,
    /// Pairs of a file and one that takes its place wherever something imports it, as with the
    /// `fileReplacements` of the Angular CLI. Both have absolute paths. The first one is still checked
    /// if the tsconfig has it.
    pub file_replacements: Vec<(String, String)>,
    /// Whether the templates are compiled in the browser. Then only the errors of TypeScript are
    /// reported, as the Angular CLI does with `aot: false`.
    pub is_jit: bool,
    /// Options of TypeScript that win over those of the tsconfig when [`NgProgram::update`] reads it
    /// again. The [`Config`] that is given to [`NgProgram::open`] has to be read with them too.
    pub command_line: CompilerOptions,
}

impl DriverOptions {
    /// Adds to a configuration what its tsconfig does not say.
    fn complete(&self, config: &mut Config) {
        config.set_angular_version(self.angular_version);
        config.file_replacements.clone_from(&self.file_replacements);
        config.is_jit = self.is_jit;
        if self.is_jit {
            // Nobody reads the others.
            let NgCompilerOptions { version, changes, .. } = config.angular;
            config.angular = NgCompilerOptions { version, changes, ..NgCompilerOptions::default() };
        }
    }

    /// The files whose classes are compiled.
    fn sources(&self, all: impl FnOnce() -> Vec<String>) -> Vec<String> {
        if self.is_jit { Vec::new() } else { all() }
    }
}

/// What happened to files since a program was made.
///
/// Paths are absolute, with `/` as separator. It does no harm to name a file that has not changed or
/// that is no part of the project: a watcher of files does not know either.
#[derive(Clone, Debug, Default)]
pub struct Changes {
    /// Files that were changed, added or removed on the disk. A directory stands for all files in it.
    pub files: Vec<String>,
    /// New texts in memory, which hide the files on the disk; `None` shows that again. An editor or
    /// a dev server has texts that are not written yet.
    pub texts: Vec<(String, Option<Arc<str>>)>,
    /// Whether there are other changes that nobody knows of, as when a watcher has lost events.
    pub is_incomplete: bool,
}

/// How long each step took.
#[derive(Clone, Copy, Debug, Default)]
pub struct Times {
    /// The program of the tsconfig: its files are read, parsed and resolved.
    pub program: Duration,
    /// The classes of its files are read.
    pub index: Duration,
    /// The scopes, and from them the type-check files.
    pub check_files: Duration,
    /// The program with the type-check files.
    pub check_program: Duration,
}

/// Whether there is a file that can be read, by the paths that a project has asked for.
type AskedFiles = SyncMap<String, bool>;

/// The files of the program, for `oxc_angular_project`.
struct ProjectHost {
    program: ProgramHost,
    allow_missing_styles: bool,
    /// The project asks for the same styles after each change.
    asked: Arc<AskedFiles>,
}

impl Host for ProjectHost {
    fn read(&self, path: &str) -> Option<Cow<'_, str>> {
        self.program.read(path)
    }

    fn exists(&self, path: &str) -> bool {
        let exists = self.asked.load(path).unwrap_or_else(|| {
            let exists = self.program.exists(path);
            self.asked.store(path.to_string(), exists);
            exists
        });
        exists || self.allow_missing_styles && has_extension(path, &STYLES)
    }

    fn is_case_sensitive(&self) -> bool {
        self.program.is_case_sensitive()
    }

    fn resolve_module(&self, specifier: &str, from: &str) -> Option<String> {
        self.program.resolve_module(specifier, from)
    }

    fn global(&self, name: &str) -> Option<GlobalValue> {
        self.program.global(name)
    }

    fn global_name(&self, name: &str) -> GlobalName {
        self.program.global_name(name)
    }

    fn ambient_modules(&self) -> Vec<AmbientModule> {
        self.program.ambient_modules()
    }
}

/// `NgtscProgram`: a project with all that has to be there before something can be reported.
pub struct NgProgram {
    /// The path of the tsconfig, and the directory that `ngc` runs in.
    configuration: (String, String),
    /// What the tsconfig was read from.
    config_files: ConfigFiles,
    /// What is wrong with the tsconfig, if anything. The rest is then that of the last one that was
    /// right.
    config_errors: Vec<Diagnostic>,
    /// The files that have changed since then.
    pending: Pending,
    /// The files that are known by another name than their own.
    links: Links,
    format_host: FormatHost,
    session: Session,
    project: Project,
    asked: Arc<AskedFiles>,
    options: DriverOptions,
    angular: NgCompilerOptions,
    extended: ExtendedTemplateChecker,
    removed_options: Vec<Diagnostic>,
    checks: Checks,
    compilation: Compilation,
    times: Times,
}

/// The files that a program has not followed yet.
#[derive(Default)]
struct Pending {
    paths: BTreeSet<String>,
    is_incomplete: bool,
}

/// What changed files mean for a program.
#[derive(Default)]
struct Effects {
    /// Files that the program or the project has read, or found missing, as these name them.
    files: BTreeSet<String>,
    /// Whether the program may have other files now, or an import may lead elsewhere.
    has_other_files: bool,
    /// Whether the tsconfig may be another one, or lead to other files.
    has_other_config: bool,
    /// Whether a `templateUrl` or a style may lead to another file.
    has_other_resources: bool,
}

/// What an update asks of all files that a program knows. That takes a while, so it asks once at
/// most, however many files have changed.
struct AllFiles<'p> {
    program: &'p NgProgram,
    fs: LibraryFs,
    names: OnceCell<Vec<&'p str>>,
    /// The names that the project has for files, by what all spellings of one have in common.
    spellings: OnceCell<FxHashMap<Cow<'p, str>, Vec<&'p str>>>,
    /// The names of the root files in the same way.
    roots: OnceCell<FxHashMap<Cow<'p, str>, &'p str>>,
    /// What is in the directories of root files.
    listings: RefCell<FxHashMap<&'p str, Entries>>,
    vanished: OnceCell<Vec<String>>,
    has_new_styles: OnceCell<bool>,
    has_lost_styles: OnceCell<bool>,
    has_new: OnceCell<bool>,
    has_lost: OnceCell<bool>,
    packages: OnceCell<Option<FxHashSet<String>>>,
}

impl<'p> AllFiles<'p> {
    fn new(program: &'p NgProgram) -> Self {
        Self {
            program,
            fs: program.session.file_system(),
            names: OnceCell::new(),
            spellings: OnceCell::new(),
            roots: OnceCell::new(),
            listings: RefCell::default(),
            vanished: OnceCell::new(),
            has_new_styles: OnceCell::new(),
            has_lost_styles: OnceCell::new(),
            has_new: OnceCell::new(),
            has_lost: OnceCell::new(),
            packages: OnceCell::new(),
        }
    }

    fn names(&self) -> &[&'p str] {
        self.names.get_or_init(|| self.program.known_files().collect())
    }

    /// What the program and the project call a file that they know. The program has one name for it, but
    /// two `templateUrl` can write it in another case.
    fn names_of(&self, path: &str) -> Vec<String> {
        let NgProgram { session, project, .. } = self.program;
        let file = session.file(path).map(|file| file.file_name().to_string());
        let mut names: Vec<String> = file.into_iter().collect();
        let overlay = session.overlay();
        if overlay.is_case_sensitive() {
            if names.is_empty() && project.has_file(path).is_some() {
                names.push(path.to_string());
            }
            return names;
        }
        let spellings = self.spellings.get_or_init(|| {
            let mut spellings: FxHashMap<_, Vec<_>> = FxHashMap::default();
            for name in project.asked_files() {
                spellings.entry(overlay.canonical(name)).or_default().push(name);
            }
            spellings
        });
        for &name in spellings.get(&overlay.canonical(path)).into_iter().flatten() {
            if !names.iter().any(|known| known == name) {
                names.push(name.to_string());
            }
        }
        names
    }

    /// Whether `include` can find a file by a name in another case than it did. It takes that from the
    /// directories, and nobody can say whether one who tells of the file does.
    fn has_other_root_name(&self, name: &str) -> bool {
        let NgProgram { session, configuration: (project, _), .. } = self.program;
        let overlay = session.overlay();
        if overlay.is_case_sensitive() {
            return false;
        }
        let roots = self.roots.get_or_init(|| {
            let names = session.root_files().iter();
            names.map(|name| (overlay.canonical(name), name.as_str())).collect()
        });
        let mut listings = self.listings.borrow_mut();
        let mut place = roots.get(&overlay.canonical(name)).and_then(|name| split(name));
        while let Some((directory, name)) = place {
            let entries = listings
                .entry(directory)
                .or_insert_with(|| self.fs.get_accessible_entries(directory));
            let mut names = entries.files.iter().chain(&entries.directories);
            if !names.clone().any(|known| known == name)
                && names.any(|known| overlay.canonical(known) == overlay.canonical(name))
            {
                return true;
            }
            // The directories above the tsconfig have the case that its path was given in.
            place = split(directory).filter(|_| !overlay.is_in(project, directory));
        }
        false
    }

    /// Those that were there, and are not any more.
    fn vanished(&self) -> &[String] {
        self.vanished.get_or_init(|| {
            let known = self.names().iter().copied();
            let known: Vec<&str> = known
                .filter(|name| !name.starts_with("bundled:") && self.program.has_file(name))
                .collect();
            let fs = &self.fs;
            let is_gone = |name: &&str| !fs.file_exists(name);
            on_workers(|| known.into_par_iter().filter(is_gone).map(str::to_string).collect())
        })
    }

    /// Whether there is a style now that was missing, or the other way round. That is all that
    /// matters of a style. A link can have led to one, or its whole directory is gone.
    fn has_other_styles(&self, is_file: bool) -> bool {
        let answer = if is_file { &self.has_new_styles } else { &self.has_lost_styles };
        *answer.get_or_init(|| {
            let mut others = Vec::new();
            self.program.asked.range(|name, &was_file| {
                if was_file != is_file && has_extension(name, &STYLES) {
                    others.push(name.clone());
                }
                true
            });
            let overlay = self.program.session.overlay();
            on_workers(|| others.into_par_iter().any(|name| overlay.is_readable(&name) == is_file))
        })
    }

    /// See [`Seen::has_new`](crate::seen::Seen::has_new).
    fn has_new(&self) -> bool {
        *self.has_new.get_or_init(|| self.program.session.seen().has_new(&self.fs))
    }

    /// See [`Seen::has_lost`](crate::seen::Seen::has_lost).
    fn has_lost(&self) -> bool {
        *self.has_lost.get_or_init(|| self.program.session.seen().has_lost(&self.fs))
    }

    /// Whether a `package.json` can be one that was found by the path of a link.
    fn has_package(&self, path: &str) -> bool {
        let packages = self.packages.get_or_init(|| self.program.session.seen().packages(&self.fs));
        let real_path = || self.fs.inner.0.make_canonical(self.fs.realpath(path));
        packages.as_ref().is_none_or(|packages| packages.contains(&real_path()))
    }
}

/// The extensions of the files that TypeScript can take for a source.
const SOURCES: [&str; 9] =
    [".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs", CONFIGURATION];
const CONFIGURATION: &str = ".json";
const TEMPLATES: [&str; 2] = [".html", ".svg"];
const STYLES: [&str; 4] = [".css", ".scss", ".sass", ".less"];

fn has_extension(path: &str, extensions: &[&str]) -> bool {
    extensions.iter().any(|extension| path.ends_with(extension))
}

/// What the steps after [`Session::open`] need of a [`Config`], which the session takes.
struct Parts {
    configuration: (String, String),
    config_files: ConfigFiles,
    config_errors: Vec<Diagnostic>,
    format_host: FormatHost,
    angular: NgCompilerOptions,
    removed_options: Vec<Diagnostic>,
    project: ProjectOptions,
    extended: ExtendedTemplateChecker,
    compilation: Compilation,
}

impl Parts {
    fn new(config: &Config) -> Self {
        let compilation = Compilation::new(config);
        let angular = config.angular.clone();
        let extended = ExtendedTemplateChecker::new(&angular, config.compiler_options().into());
        Self {
            configuration: (config.project.clone(), config.current_directory.clone()),
            config_files: config.config_files.clone(),
            config_errors: config.errors.clone(),
            format_host: FormatHost::new(config),
            project: config.project_options(),
            extended,
            removed_options: config.removed_options.clone(),
            angular,
            compilation,
        }
    }
}

impl NgProgram {
    /// Makes the programs and the type-check files of a tsconfig. The files are read from
    /// `overlay`, from which the configuration has to be read too.
    pub fn open(mut config: Config, overlay: &Arc<Overlay>, options: DriverOptions) -> Self {
        options.complete(&mut config);
        let parts = Parts::new(&config);
        let started = Instant::now();
        let session = Session::open(config, Arc::clone(overlay), options.checkers);
        Self::analyze(session, parts, options, started.elapsed())
    }

    /// The program after changes. All that it reports is what a new one would report.
    ///
    /// The tsconfig is read again if it may have changed. If there is something wrong with it, that
    /// is all that is reported ([`Self::compile`]) until it is right again.
    #[must_use]
    pub fn update(mut self, changes: &Changes) -> Self {
        let started = Instant::now();
        let overlay = Arc::clone(self.session.overlay());
        let Changes { files, texts, is_incomplete } = changes;
        self.pending.paths.extend(files.iter().map(|path| trimmed(path).to_string()));
        for (path, text) in texts {
            let is_other = match text {
                Some(text) => overlay.set(path, Arc::clone(text)),
                None => overlay.remove(path),
            };
            if is_other {
                self.pending.paths.insert(path.clone());
            }
        }
        self.pending.is_incomplete |= is_incomplete;
        let effects = self.effects();
        let has_other_config = effects.has_other_config
            || !self.config_errors.is_empty()
            || self.pending.paths.iter().any(|path| self.config_files.depend_on(path));

        let mut config = None;
        if has_other_config {
            let (project, current_directory) = &self.configuration;
            let options =
                CompilerOptions { no_emit: Tristate::True, ..self.options.command_line.clone() };
            let mut new = Config::read(project, current_directory, Some(&options), &overlay);
            self.config_errors = std::mem::take(&mut new.errors);
            if !self.config_errors.is_empty() {
                self.config_files = new.config_files;
                return self;
            }
            self.options.complete(&mut new);
            let parts = Parts::new(&new);
            let is_same = *new.compiler_options() == *self.session.options_of_config()
                && new.installed_typescript == self.session.file_system().typescript
                && new.reference_options.as_ref() == self.session.reference_options()
                && parts.project == *self.project.options()
                && parts.angular == self.angular;
            if !is_same {
                self.pending = Pending::default();
                return self.reconfigure(new);
            }
            if new.config_files != self.config_files
                || new.file_names() != self.session.root_files()
            {
                config = Some((new, parts));
            }
        }
        if std::mem::take(&mut self.pending).is_incomplete {
            self.session.forget_all_files();
        }
        self.follow(effects, config, started);
        self
    }

    /// Finds out what the changed files are to the program.
    fn effects(&mut self) -> Effects {
        let mut effects = Effects::default();
        if self.pending.is_incomplete {
            self.links = Links::default();
            effects.files.extend(self.known_files().map(str::to_string));
            effects.has_other_files = true;
            effects.has_other_config = true;
            effects.has_other_resources = true;
            return effects;
        }
        let overlay = self.session.overlay();
        let mut links = std::mem::take(&mut self.links);
        let all = AllFiles::new(self);
        let fs = &all.fs;
        links.learn(all.names().iter().copied(), fs);
        let mut has_lost_links = false;
        for path in &self.pending.paths {
            // What kind of file it is does not depend on the case either: a directory can have a
            // `Package.json`.
            let canonical = overlay.canonical(path);
            let is_file = overlay.exists(path);
            let mut names = all.names_of(path);
            let is_directory = !is_file && fs.directory_exists(path);
            let known = || all.names().iter().filter(|name| overlay.is_in(name, path));
            let was_directory = || known().next().is_some();
            if names.is_empty() && (is_directory || !is_file && was_directory()) {
                // Whatever is or was in the directory.
                effects.files.extend(known().map(ToString::to_string));
                effects.files.extend(links.names_in(&canonical).cloned());
                if is_directory {
                    let real_path = overlay.make_canonical(fs.realpath(path));
                    effects.files.extend(links.names_in(&real_path).cloned());
                } else if !links.is_empty() {
                    has_lost_links = true;
                }
                effects.has_other_files = true;
                effects.has_other_config = true;
                effects.has_other_resources = true;
                continue;
            }
            let is_source = has_extension(&canonical, &SOURCES);
            // Someone else can call it by the path of a link too. A text in memory is that of one
            // name.
            let can_be_linked = !links.is_empty()
                || names.is_empty() && (is_source || has_extension(&canonical, &TEMPLATES));
            if can_be_linked && overlay.text(path).is_none() {
                if is_file {
                    let real_path = fs.realpath(path);
                    let own = all.names_of(&real_path);
                    let others = links.names_of(&overlay.canonical(&real_path)).iter().cloned();
                    for name in others.chain(own) {
                        if !names.contains(&name) {
                            names.push(name);
                        }
                    }
                } else {
                    // One that is not there any more has no real path.
                    has_lost_links = true;
                }
            }
            let seen = self.session.seen();
            for name in names.iter().filter(|name| has_extension(name, &SOURCES)) {
                effects.has_other_config |= is_file && all.has_other_root_name(name);
                effects.has_other_files |= is_file && seen.has_other_real_path(name, fs);
                let was_file = self.has_file(name);
                // The tsconfig can lead to one that nobody could read. It may be gone now, or have a
                // text.
                if was_file != overlay.exists(name)
                    || !was_file && self.session.root_files().contains(name)
                {
                    effects.has_other_files = true;
                    effects.has_other_config = true;
                }
            }
            let is_other =
                |name: &String| Some(self.asked.load(name)? != overlay.is_readable(name));
            let asked: Vec<bool> = names.iter().chain([path]).filter_map(is_other).collect();
            effects.has_other_resources = effects.has_other_resources
                || asked.contains(&true)
                || asked.is_empty()
                    && (!is_file || has_extension(&canonical, &STYLES))
                    && all.has_other_styles(is_file);
            let is_package = canonical.ends_with("/package.json");
            effects.has_other_files = effects.has_other_files
                || seen.is_outdated(path, overlay)
                || is_package && seen.has_seen_file(path)
                || names.is_empty()
                    && is_source
                    && overlay.text(path).is_none()
                    && (all.has_new() || is_package && all.has_package(path))
                // Nobody says whether it was a directory, but the names of most files tell.
                || names.is_empty()
                    && !is_file
                    && ![&[".ts", CONFIGURATION][..], &TEMPLATES, &STYLES]
                        .iter()
                        .any(|extensions| has_extension(&canonical, extensions))
                    && all.has_lost();
            // `include` can lead to it, or `extends`.
            effects.has_other_config |=
                has_extension(&canonical, &[CONFIGURATION]) || names.is_empty() && is_source;
            effects.files.extend(names);
        }
        if has_lost_links {
            for name in all.vanished() {
                let is_source = has_extension(name, &SOURCES);
                effects.has_other_files |= is_source;
                effects.has_other_config |= is_source;
                effects.has_other_resources |= self.asked.load(name) == Some(true);
                effects.files.insert(name.clone());
            }
        }
        if effects.has_other_files && !links.is_empty() {
            links = Links::default();
        }
        self.pending.paths.iter().chain(&effects.files).for_each(|path| links.forget(path));
        self.links = links;
        effects
    }

    /// The files that the program or the project has read, or found missing.
    fn known_files(&self) -> impl Iterator<Item = &str> {
        let files = self.session.program().get_source_files().iter();
        let sources = files.filter(|&&file| !self.session.is_check_file(file));
        sources.map(|file| file.get().file_name()).chain(self.project.asked_files())
    }

    /// Whether the program or the project has read a file.
    fn has_file(&self, name: &str) -> bool {
        self.session.file(name).is_some() || self.project.has_file(name) == Some(true)
    }

    /// Does what [`Self::analyze`] does, as far as a change can make a difference.
    fn follow(&mut self, effects: Effects, config: Option<(Config, Parts)>, started: Instant) {
        let Effects { files, has_other_files, has_other_resources, .. } = effects;
        let names: Vec<&str> = files.iter().map(String::as_str).collect();
        let mut started = started;
        let mut lap = || std::mem::replace(&mut started, Instant::now()).elapsed();

        self.session.hold();
        self.session.forget_files(names.iter().copied());
        if has_other_files || has_other_resources {
            for name in self.asked.keys() {
                if has_other_resources || files.contains(&name) {
                    self.asked.delete(&name);
                }
            }
        }
        if has_other_files || config.is_some() {
            self.session.forget_file_system();
        }
        let is_rebuilt = if let Some((config, parts)) = config {
            let Parts { config_files, format_host, removed_options, compilation, .. } = parts;
            self.config_files = config_files;
            self.format_host = format_host;
            self.removed_options = removed_options;
            self.compilation.construction_diagnostics = compilation.construction_diagnostics;
            self.compilation.entry_point = compilation.entry_point;
            self.session.set_config(config);
            true
        } else if has_other_files {
            self.session.make_again();
            true
        } else {
            let is_in_program = |name: &&str| self.session.file(name).is_some();
            let changed: Vec<&str> = names.iter().copied().filter(is_in_program).collect();
            let changes = ProgramChanges { changed: &changed, ..ProgramChanges::default() };
            self.session.update_held(changes).rebuilt
        };
        self.times.program = lap();

        // Each import leads where it leads in the new program.
        let sources =
            is_rebuilt.then(|| self.options.sources(|| self.session.sources_without_check_files()));
        let known = |name: &&str| self.project.has_file(name).is_some();
        let paths: Vec<&str> = names.into_iter().filter(known).collect();
        let changes = FileChanges {
            paths: &paths,
            sources: sources.as_deref(),
            all_check_files: has_other_resources,
        };
        let update = on_workers(|| self.project.update_files(changes));
        let changed: FxHashSet<FileId> = paths.iter().map(|path| self.project.file(path)).collect();
        let mut sources = update.affected;
        let known: FxHashSet<FileId> = sources.iter().copied().collect();
        let others = self.project.sources().iter().copied();
        let others = others.filter(|source| !known.contains(source));
        sources.extend(others.filter(|&source| self.checks.points_to(source, &changed)));
        self.times.index = lap();

        self.make_check_files(Affected {
            sources: &sources,
            changed: &changed,
            all_classes: update.has_other_meaning,
        });
        self.session.settle();
        self.times.check_program = lap();
    }

    /// The program of another tsconfig, or of the same one after a change. A file is not parsed
    /// again if it is as it was.
    #[must_use]
    pub fn reconfigure(self, mut config: Config) -> Self {
        let Self { mut session, options, .. } = self;
        options.complete(&mut config);
        let parts = Parts::new(&config);
        let started = Instant::now();
        session.forget_all_files();
        session.reconfigure(config);
        Self::analyze(session, parts, options, started.elapsed())
    }

    /// `analyzeSync`, and what makes the second program.
    fn analyze(
        mut session: Session,
        parts: Parts,
        options: DriverOptions,
        program: Duration,
    ) -> Self {
        let Parts {
            configuration,
            config_files,
            config_errors,
            format_host,
            angular,
            removed_options,
            project,
            extended,
            compilation,
        } = parts;
        let started = Instant::now();
        let sources = options.sources(|| session.source_files().map(str::to_string).collect());
        let asked = Arc::<AskedFiles>::default();
        let host = ProjectHost {
            program: session.host(),
            allow_missing_styles: options.allow_missing_styles,
            asked: Arc::clone(&asked),
        };
        let project = on_workers(|| Project::open(Box::new(host), project, &sources));
        let index = started.elapsed();
        session.hold();
        let mut program = Self {
            configuration,
            config_files,
            config_errors,
            pending: Pending::default(),
            links: Links::default(),
            format_host,
            session,
            project,
            asked,
            options,
            angular,
            extended,
            removed_options,
            checks: Checks::default(),
            compilation,
            times: Times { program, index, ..Times::default() },
        };
        let started = Instant::now();
        let sources = program.project.sources().to_vec();
        program.make_check_files(Affected {
            sources: &sources,
            changed: &FxHashSet::default(),
            all_classes: true,
        });
        program.session.settle();
        program.times.check_program = started.elapsed().saturating_sub(program.times.check_files);
        program
    }

    /// Makes the type-check files of some sources, and a program that has them.
    fn make_check_files(&mut self, affected: Affected<'_>) {
        let started = Instant::now();
        let Self { session, project, checks, compilation, extended, angular, .. } = self;
        let changes = make_check_files(project, angular, extended, checks, affected, compilation);
        self.times.check_files = started.elapsed();

        let changed = changes.changed.iter().map(|&place| &compilation.check_files[place]);
        session.forget_check_files(changed.clone().map(|file| file.path.as_str()));
        let changed: Vec<(&str, &str)> =
            changed.map(|file| (file.path.as_str(), file.text.as_str())).collect();
        let removed: Vec<&str> = changes.removed.iter().map(String::as_str).collect();
        // The end of a file with an error in its syntax can be anywhere. Nobody asks for the
        // templates then.
        let additions = changes.additions.iter();
        let additions = additions.map(|(path, text)| (path.as_str(), text.as_str()));
        let is_complete =
            |path: &str| session.file(path).is_some_and(|it| it.diagnostics().is_empty());
        let additions: Vec<_> = additions.filter(|(path, _)| is_complete(path)).collect();
        session.update_held(ProgramChanges {
            check_files: &changed,
            removed_check_files: &removed,
            additions: Some(&additions),
            ..ProgramChanges::default()
        });
    }

    /// The files that the reports depend on: tsconfigs, sources, templates and styles, and each
    /// `package.json` that says what kind of module a source is. All of them are there, and have
    /// the names that diagnostics have for them.
    ///
    /// Those in `node_modules` are not among them, unless a link leads to their package, as in a
    /// workspace. These have their real path. The libraries of TypeScript are left out too.
    ///
    /// If there is something wrong with the tsconfig, the others are those of the last one that was
    /// right: what happens to them counts as soon as it is right again.
    pub fn used_files(&self) -> Vec<String> {
        let Self { session, project, .. } = self;
        let mut files = UsedFiles::new(session.overlay(), &self.configuration.0);
        self.config_files.names().for_each(|name| {
            files.add(name);
        });
        let program = session.program();
        let mut packages = FxHashSet::default();
        for &file in program.get_source_files() {
            let is_left_out =
                session.is_check_file(file) || program.is_source_file_default_library(file.path());
            if is_left_out || !files.add(file.file_name()) {
                continue;
            }
            let package = &program.get_source_file_meta_data(file.path()).package_json_directory;
            if !package.is_empty() && packages.insert(package) {
                files.add_package(package);
            }
        }
        // The project has read more: what a class has named before.
        let resources = on_workers(|| {
            let sources = project.sources().par_iter();
            let classes = sources.flat_map_iter(|&source| project.classes(source));
            classes.flat_map_iter(|class| resources(project, class)).collect::<Vec<_>>()
        });
        for name in &resources {
            if project.has_file(name) == Some(true) || self.asked.load(name) == Some(true) {
                files.add(name);
            }
        }
        files.into_names()
    }

    /// What is wrong with the tsconfig. `ngc` stops here if there is anything.
    pub fn config_errors(&self) -> &[Diagnostic] {
        &self.config_errors
    }

    /// Everything that `ngc --noEmit` says about the project.
    pub fn compile(&self) -> Compiled {
        if !self.config_errors.is_empty() {
            let format_host = FormatHost::without_options(self.configuration.1.as_str());
            return Compiled { diagnostics: self.config_errors.clone(), format_host };
        }
        let format_host = self.format_host.clone();
        Compiled { diagnostics: self.stages().gather(), format_host }
    }

    /// What each stage of `ngc` reports, if the tsconfig has [no errors](Self::config_errors).
    pub fn stages(&self) -> Stages<'_> {
        Stages::new(&self.session, &self.angular, &self.removed_options, &self.compilation)
    }

    /// The program with the type-check files.
    pub fn session(&self) -> &Session {
        &self.session
    }

    /// The classes of the project.
    pub fn project(&self) -> &Project {
        &self.project
    }

    /// The type-check files, and what was found on the way to them.
    pub fn compilation(&self) -> &Compilation {
        &self.compilation
    }

    /// How long the steps of [`Self::open`] took.
    pub fn times(&self) -> &Times {
        &self.times
    }
}

/// Makes the type-check files of some sources of a project.
fn make_check_files(
    project: &Project,
    angular: &NgCompilerOptions,
    extended: &ExtendedTemplateChecker,
    checks: &mut Checks,
    affected: Affected<'_>,
    compilation: &mut Compilation,
) -> CheckFileChanges {
    let registry = Registry::new(project);
    let scopes = TypeCheckScopes::new(&registry);
    let doc_page_base_url = compilation.doc_page_base_url.clone();
    let config = angular.type_checking_config(/* supports inline code */ false);
    let options = CheckOptions {
        // A source is copied into its type-check file if it would have to have code in it.
        config: &config,
        inlining: InliningMode::CopySourceToTcb,
        type_check_host_bindings: angular.checks_host_bindings(),
        doc_page_base_url: &doc_page_base_url,
        failed: None,
    };
    let changes = checks.update(&registry, &scopes, options, extended, affected, compilation);
    if let Some((_, graph)) = &mut compilation.entry_point {
        *graph = ReferenceGraph::new(&registry);
    }
    changes
}

/// `PerformCompilationResult`: everything that `ngc --noEmit` says about a project.
#[derive(Clone, Debug)]
pub struct Compiled {
    /// All diagnostics, in the order in which they are printed.
    pub diagnostics: Vec<Diagnostic>,
    /// What the text of the diagnostics depends on.
    pub format_host: FormatHost,
}

impl Compiled {
    /// The exit code of `ngc`.
    pub fn exit_code(&self) -> i32 {
        exit_code(&self.diagnostics)
    }
}

/// `readConfiguration` for `ngc --noEmit`.
pub fn read_configuration(project: &str, current_directory: &str, files: &Arc<Overlay>) -> Config {
    let options = CompilerOptions { no_emit: Tristate::True, ..CompilerOptions::default() };
    Config::read(project, current_directory, Some(&options), files)
}

/// Checks the project of a tsconfig, whose path may also be that of its directory, as
/// `ngc --noEmit -p <project>` does in `current_directory`.
pub fn perform_compilation(
    project: &str,
    current_directory: &str,
    files: &Arc<Overlay>,
    options: DriverOptions,
) -> Compiled {
    let mut config = read_configuration(project, current_directory, files);
    if !config.errors.is_empty() {
        let format_host = FormatHost::without_options(current_directory);
        return Compiled { diagnostics: std::mem::take(&mut config.errors), format_host };
    }
    NgProgram::open(config, files, options).compile()
}
