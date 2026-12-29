//! A project that is type checked, and checked again after changes.
//!
//! The counterpart of ngtsc's `ProgramDriver` (`ngtsc/program_driver`): it makes a program of the
//! tsconfig's files and the type-check files, and a new one when texts change.
//!
//! The memory model follows tsrs's own watch mode (`tsrs_execute::watcher`, `watchmem`): every
//! parsed version of a file, the loader's data and every checker live in regions that are dropped
//! once a newer program has replaced them.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::SystemTime;

use oxc_angular_binder::changes::Changes;
use rustc_hash::{FxHashMap, FxHashSet};
use tsrs_ast::{SourceFile, SourceFileParseOptions};
use tsrs_checker::Checker;
use tsrs_compiler::checkerpool::PooledChecker;
use tsrs_compiler::{
    CompilerHost, Context, Program, ProgramOptions, ProgramRegions, SharedProgramData,
};
use tsrs_core::arena::Region;
use tsrs_core::tspath::{self, Path};
use tsrs_core::{CompilerOptions, P};
use tsrs_tsoptions::ParsedCommandLine;
use tsrs_vfs::{FS, bundled};

use crate::additions::Additions;
use crate::config::Config;
use crate::diagnostic::{Diagnostic, SourceTexts, from_tsrs, sort_and_deduplicate};
use crate::host::{CurrentProgram, ProgramHost};
use crate::kept::{Before, FileGraph, Found, Kept};
use crate::library::{InstalledTypeScript, LibraryFs, PackageFs, TypeScriptVersion};
use crate::missing_heads::with_head;
use crate::namespace_imports::{self, Interop};
use crate::overlay::Overlay;
use crate::own_errors::own_errors;
use crate::resolver::{References, create_module_resolver};
use crate::seen::{Seen, SeenFs};
use crate::source_text::SourceText;

/// How the checkers of a process run. tsrs keeps these settings in process-wide state, so there
/// is one configuration for all sessions of a process.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    /// tsrs's `--fast`: checkers share results, and with `skipLibCheck` the members of declaration
    /// files are parsed when they are needed.
    pub fast: bool,
}

/// The settings of the process, and whether declaration files are parsed lazily.
static SETTINGS: OnceLock<Settings> = OnceLock::new();
static LAZY_DECLARATIONS: OnceLock<()> = OnceLock::new();

/// Decides on the [`Settings`] of the process. Only the first call does; it returns the settings
/// that are in effect.
///
/// [`Session::open`] calls it with the defaults if nothing has. Nothing of tsrs runs before one of
/// them: no thread, and no memory is reserved.
pub fn configure(settings: Settings) -> Settings {
    *SETTINGS.get_or_init(|| {
        if settings.fast {
            tsrs_core::fast::set_enabled(true);
            Checker::enable_shared_results_by_default();
        }
        // Each file's tree and binder data go to the file's own region, so replacing a file can
        // free it.
        tsrs_compiler::bind_in_file_regions();
        settings
    })
}

/// The stack of a checker's thread in tsrs.
pub(crate) const STACK_SIZE: usize = 512 << 20;

/// Runs something on a thread with as much stack as tsrs gives to its checkers.
///
/// tsrs recurses as deep as code is nested. With one checker, or for one changed file, it does so
/// on the thread that calls it, and a process ends when a stack does.
pub(crate) fn with_large_stack<T: Send>(run: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("typecheck".to_string())
            .stack_size(STACK_SIZE)
            .spawn_scoped(scope, run)
            .expect("the system can start a thread")
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

/// Runs something on the threads that tsrs parses with, and what is parallel in it too.
///
/// Their stacks are large enough for the deepest source and template that is compiled, which those
/// of the default pool are not. Whoever opens an `oxc_angular_project` has to do that in here.
pub fn on_workers<T: Send>(run: impl FnOnce() -> T + Send) -> T {
    tsrs_compiler::worker_pool().install(run)
}

/// A lock whose data stays valid when a thread panics while it holds the lock: nothing in this
/// module leaves a map half changed.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Copy)]
struct CachedFile {
    file: P<SourceFile>,
    modified: Option<SystemTime>,
    /// Whether the text can be another one now, whatever the time says: two edits can have the same.
    is_suspect: bool,
}

/// Parsed files by path, and the region of each parsed version by its address.
#[derive(Default)]
struct FileCache {
    files: Mutex<FxHashMap<Path, CachedFile>>,
    regions: Mutex<FxHashMap<usize, Region>>,
    /// Whether somebody has told of a change, so that few files at a time are parsed from now on.
    is_updated: AtomicBool,
}

impl FileCache {
    /// Takes the regions of the versions that are not in `live`.
    fn take_dead(&self, live: &FxHashSet<usize>) -> Vec<Region> {
        lock(&self.regions)
            .extract_if(|address, _| !live.contains(address))
            .map(|(_, region)| region)
            .collect()
    }

    /// Has the text of a file compared before it is used again.
    fn suspect(&self, path: &Path) {
        if let Some(cached) = lock(&self.files).get_mut(path) {
            cached.is_suspect = true;
        }
    }

    fn suspect_all(&self) {
        lock(&self.files).values_mut().for_each(|cached| cached.is_suspect = true);
    }
}

/// tsrs's host, with the parsed files of earlier programs.
struct Host {
    /// Reads the sources.
    inner: Arc<dyn CompilerHost>,
    /// What the resolver of modules sees, if that is not the same.
    packages: Option<PackageFs>,
    cache: Arc<FileCache>,
}

impl CompilerHost for Host {
    fn fs(&self) -> &dyn FS {
        match &self.packages {
            Some(packages) => packages,
            None => self.inner.fs(),
        }
    }
    fn default_library_path(&self) -> &str {
        self.inner.default_library_path()
    }
    fn get_current_directory(&self) -> &str {
        self.inner.get_current_directory()
    }
    fn trace(&self, message: &'static tsrs_diagnostics::Message, args: &[&dyn std::fmt::Display]) {
        self.inner.trace(message, args);
    }
    fn get_source_file(&self, options: SourceFileParseOptions) -> Option<P<SourceFile>> {
        let info = self.inner.fs().stat(&options.file_name);
        let modified = info.as_ref().and_then(tsrs_vfs::FileInfo::mod_time);
        let cached = lock(&self.cache.files).get(&options.path).copied();
        if let Some(mut cached) = cached
            // A file can change its format with the `package.json` above it.
            && *cached.file.parse_options() == options
        {
            let is_known = !cached.is_suspect && cached.modified == modified;
            let is_same = is_known
                || self.inner.fs().read_file(&options.file_name).as_deref()
                    == Some(cached.file.text());
            if is_same {
                if !is_known {
                    (cached.modified, cached.is_suspect) = (modified, false);
                    lock(&self.cache.files).insert(options.path, cached);
                }
                return Some(cached.file);
            }
        }
        // Text, tree and binder data take about eight times the text (tsrs_execute watchmem.rs).
        let size = info.map_or(0, |info| usize::try_from(info.size()).unwrap_or(0));
        let first_chunk = size.saturating_mul(10).saturating_add(4 << 10).min(64 << 20);
        // The files of the first check stay together, away from the short-lived regions. A slab is
        // free once all its regions are, and tsrs has 32 GiB for all of them: a file that was edited
        // alone must not keep a large one (16 MiB).
        let region = if self.cache.is_updated.load(Ordering::Relaxed) {
            Region::new(first_chunk)
        } else {
            Region::new_in_large_slabs(first_chunk)
        };
        let path = options.path.clone();
        let file = {
            let _scope = region.enter();
            self.inner.get_source_file(options)
        };
        region.trim();
        let file = file?;
        lock(&self.cache.regions).insert(file.addr(), region);
        lock(&self.cache.files).insert(path, CachedFile { file, modified, is_suspect: false });
        Some(file)
    }
    fn get_content_mapped_source_files(
        &self,
        options: SourceFileParseOptions,
        mapper: &tsrs_contentmapper::Mapper,
    ) -> Result<tsrs_contentmapper::SourceFiles, tsrs_contentmapper::Error> {
        self.inner.get_content_mapped_source_files(options, mapper)
    }
    fn content_mapper_project(&self) -> Option<Arc<dyn tsrs_contentmapper::Project>> {
        self.inner.content_mapper_project()
    }
    fn get_resolved_project_reference(
        &self,
        file_name: &str,
        path: Path,
    ) -> Option<P<ParsedCommandLine>> {
        self.inner.get_resolved_project_reference(file_name, path)
    }
}

/// What changed since the last program.
#[derive(Clone, Copy, Debug, Default)]
pub struct ProgramChanges<'c> {
    /// Files of the program with a new text, on the disk or in the [`Overlay`], by path.
    pub changed: &'c [&'c str],
    /// New type-check files, or new texts of those that there are: path and text.
    pub check_files: &'c [(&'c str, &'c str)],
    /// Type-check files that there are no longer.
    pub removed_check_files: &'c [&'c str],
    /// All [`Additions`], by path, if they can be other ones.
    pub additions: Option<&'c [(&'c str, &'c str)]>,
    /// The files of the tsconfig, if any were added or removed.
    pub file_names: Option<&'c [String]>,
}

/// What [`Session::update`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UpdateStats {
    /// How many files were replaced in place.
    pub replaced: usize,
    /// Whether the program was built again from the parsed files.
    pub rebuilt: bool,
}

/// After this many changed files, a new program is made at once. Each replaced file costs a copy
/// of the program's tables.
const MAX_REPLACED_FILES: usize = 16;

/// So many files are checked by one type checker, and more by all that a program has. Each has to
/// find out about the types of the libraries on its own.
const MAX_LONE_FILES: usize = 8;

/// The program of a tsconfig and its type-check files.
pub struct Session {
    config: ProgramConfig,
    checkers: Option<i64>,
    /// The names of the type-check files, which are root files too.
    check_files: BTreeMap<Path, String>,
    overlay: Arc<Overlay>,
    /// What only the type checker sees.
    additions: Arc<Additions>,
    cache: Arc<FileCache>,
    /// It is not to be kept: the next change frees it.
    pub(crate) program: &'static Program,
    /// The same, for the hosts of this session.
    current: Arc<CurrentProgram>,
    /// What the programs since the last full build share.
    shared: SharedProgramData,
    regions: Arc<ProgramRegions>,
    /// The command line of the last full build.
    command_line_region: Region,
    /// The files of the last full build, whose data later programs may still use.
    full_build_files: Vec<P<SourceFile>>,
    texts: Mutex<FxHashMap<usize, Arc<SourceText>>>,
    /// What the programs know of the file system.
    seen: Arc<Seen>,
    /// What was found in the files, as far as it is still true.
    kept: Mutex<Kept>,
    /// That of the last full build.
    graph: OnceLock<FileGraph>,
    /// The program that `kept` is about, if there is a newer one.
    before: Option<Before>,
    /// What the current program allocates when it is asked why files are in it.
    reasons: OnceLock<Scratch>,
    /// It is only valid for the current program.
    lone_checker: Mutex<Option<LoneChecker>>,
}

/// Memory for what is asked of a program. Without it, tsrs allocates that until the process ends.
struct Scratch {
    region: Region,
    /// tsrs keeps diagnostics apart: they have a longer life than most of the rest.
    diagnostics: Region,
}

impl Scratch {
    fn new(size: usize) -> Self {
        Self { region: Region::new_scratch(size), diagnostics: Region::new_scratch(64 << 10) }
    }

    /// Does something for which the memory of this is used.
    fn run<T>(&self, run: impl FnOnce() -> T) -> T {
        let _scope = self.region.enter_scratch();
        let _route = self.diagnostics.route_diagnostics();
        run()
    }
}

/// A type checker for a few files. A program's own checkers are all made as soon as one is needed.
struct LoneChecker {
    checker: PooledChecker,
    /// It has to be freed after the checker.
    scratch: Scratch,
}

impl LoneChecker {
    fn new(program: &'static Program) -> Self {
        let scratch = Scratch::new(1 << 20);
        let checker = scratch.run(|| PooledChecker::new(tsrs_checker::new_checker(program)));
        Self { checker, scratch }
    }

    fn run<T>(&mut self, run: impl FnOnce(&mut Checker) -> T) -> T {
        let Self { checker, scratch } = self;
        scratch.run(|| run(checker))
    }
}

/// The part of a [`Config`] that programs are made of.
struct ProgramConfig {
    command_line: ParsedCommandLine,
    options: CompilerOptions,
    /// Those of the [`Config`].
    original_options: CompilerOptions,
    current_directory: String,
    interop: Interop,
    /// See [`Config::guesses_root_dir`].
    guesses_root_dir: bool,
    /// See [`Config::given_root_dir`].
    given_root_dir: String,
    /// What the version of Angular changed.
    changes: Changes,
    /// See [`LibraryFs`].
    typescript: Option<Arc<InstalledTypeScript>>,
    /// See [`Config::reference_options`].
    reference_options: Option<CompilerOptions>,
    /// See [`Config::typescript_version`].
    typescript_version: TypeScriptVersion,
    /// See [`DriverOptions`](crate::driver::DriverOptions), as the next one.
    file_replacements: Vec<(String, String)>,
    is_jit: bool,
    /// What `command_line` points to.
    _region: Region,
}

impl ProgramConfig {
    fn new(config: Config, checkers: Option<i64>, settings: Settings) -> Self {
        let typescript_version = config.typescript_version();
        let Config {
            project,
            angular,
            command_line,
            mut options,
            region,
            interop,
            guesses_root_dir,
            given_root_dir,
            installed_typescript: typescript,
            reference_options,
            file_replacements,
            is_jit,
            ..
        } = config;
        let original_options = options.clone();
        options.checkers = checkers;
        if settings.fast && options.skip_lib_check.is_true() && tsrs_compiler::lazy_dts_allowed() {
            LAZY_DECLARATIONS.get_or_init(tsrs_compiler::enable_lazy_dts);
        }
        if LAZY_DECLARATIONS.get().is_some() {
            // Cannot be undone, and declaration files that are parsed lazily cannot be checked.
            options.skip_lib_check = tsrs_core::Tristate::True;
        }
        let current_directory = tspath::get_directory_path(&project);
        Self {
            command_line,
            options,
            original_options,
            current_directory,
            interop,
            guesses_root_dir,
            given_root_dir,
            changes: angular.changes,
            typescript,
            reference_options,
            typescript_version,
            file_replacements,
            is_jit,
            _region: region,
        }
    }
}

impl Session {
    /// Makes the program of a tsconfig. Its files are read from `overlay`, which has to be the one
    /// that the configuration was read from.
    ///
    /// `checkers` is the number of checkers, which work at the same time; `None` lets tsrs decide.
    pub fn open(config: Config, overlay: Arc<Overlay>, checkers: Option<usize>) -> Self {
        let settings = configure(Settings::default());
        // The checker count is an ordinary compiler option in tsrs.
        let checkers = checkers.and_then(|count| i64::try_from(count.max(1)).ok());
        let config = ProgramConfig::new(config, checkers, settings);
        let cache = Arc::new(FileCache::default());
        let check_files = BTreeMap::new();
        let seen = Arc::new(Seen::new(overlay.is_case_sensitive()));
        let additions = Arc::new(Additions::new(overlay.is_case_sensitive()));
        let files = Build::files(&config, &overlay, &additions, &seen);
        let build =
            with_large_stack(|| Build::new(&config, &check_files, &overlay, &files, &cache));
        let current = Arc::new(CurrentProgram::default());
        current.set(Some(build.program));
        Self {
            config,
            checkers,
            check_files,
            overlay,
            additions,
            cache,
            program: build.program,
            current,
            shared: tsrs_compiler::shared_program_data(build.program),
            regions: build.regions,
            command_line_region: build.command_line_region,
            full_build_files: build.program.get_source_files().to_vec(),
            texts: Mutex::default(),
            seen,
            kept: Mutex::default(),
            graph: OnceLock::new(),
            before: None,
            reasons: OnceLock::new(),
            lone_checker: Mutex::default(),
        }
    }

    /// Makes the program of another tsconfig, or of the same one after a change, with every file
    /// that is as it was. There are no type-check files in it.
    ///
    /// The configuration has to be read from the [`overlay`](Self::overlay) of this session.
    pub fn reconfigure(&mut self, config: Config) {
        for name in std::mem::take(&mut self.check_files).values() {
            self.overlay.remove(name);
        }
        self.set_additions(&[]);
        *lock(&self.kept) = Kept::default();
        self.forget_file_system();
        self.set_config(config);
        self.settle();
    }

    /// Makes the program with what may be another command line, but the same options. See
    /// [`Self::hold`].
    pub(crate) fn set_config(&mut self, config: Config) {
        self.hold();
        let config = ProgramConfig::new(config, self.checkers, configure(Settings::default()));
        let old = std::mem::replace(&mut self.config, config);
        with_large_stack(|| self.rebuild());
        // The old program used it.
        drop(old);
    }

    /// Makes the program again. See [`Self::hold`].
    pub(crate) fn make_again(&mut self) {
        with_large_stack(|| self.rebuild());
    }

    /// The options of the configuration, without what the session has changed in them.
    pub(crate) fn options_of_config(&self) -> &CompilerOptions {
        &self.config.original_options
    }

    /// See [`Config::reference_options`].
    pub(crate) fn reference_options(&self) -> Option<&CompilerOptions> {
        self.config.reference_options.as_ref()
    }

    /// Has files read again by the next program, whatever their times say: two edits can have the
    /// same.
    pub fn forget_files<'f>(&self, names: impl IntoIterator<Item = &'f str>) {
        self.cache.is_updated.store(true, Ordering::Relaxed);
        self.forget_texts(names);
    }

    fn forget_texts<'f>(&self, names: impl IntoIterator<Item = &'f str>) {
        for name in names {
            self.cache.suspect(&self.path(name));
            self.seen.forget_file(name);
        }
    }

    /// The same for all files.
    pub(crate) fn forget_all_files(&self) {
        self.cache.is_updated.store(true, Ordering::Relaxed);
        self.cache.suspect_all();
    }

    /// Has the next program look again which files there are.
    pub(crate) fn forget_file_system(&mut self) {
        self.seen = Arc::new(Seen::new(self.overlay.is_case_sensitive()));
    }

    /// What the programs know of the file system.
    pub(crate) fn seen(&self) -> &Seen {
        &self.seen
    }

    /// Keeps what is known of the current program, however many follow it until [`Self::settle`].
    pub(crate) fn hold(&mut self) {
        self.before.get_or_insert_with(|| Before::new(self.program));
    }

    /// Forgets what is not true any more since [`Self::hold`], and frees the files that are not
    /// used.
    pub(crate) fn settle(&mut self) {
        let Some(before) = self.before.take() else { return };
        let files = self.file_system();
        let (kept, graph) = (&self.kept, &mut self.graph);
        let text = |file| text_of(&self.texts, file, &files);
        with_large_stack(|| lock(kept).update(&before, self.program, graph, text));
        let files = self.program.files_by_path();
        lock(&self.cache.files).retain(|path, _| files.contains_key(path));
        self.free_dead_files();
    }

    /// Forgets what was found in type-check files.
    pub(crate) fn forget_check_files<'f>(&self, paths: impl IntoIterator<Item = &'f str>) {
        let mut kept = lock(&self.kept);
        for path in paths {
            kept.templates.remove(&self.path(path));
        }
    }

    pub(crate) fn kept(&self) -> MutexGuard<'_, Kept> {
        lock(&self.kept)
    }

    /// The program. Not to be kept: the next change frees it.
    pub fn program(&self) -> &Program {
        self.program
    }

    /// The file system of the program.
    pub fn overlay(&self) -> &Arc<Overlay> {
        &self.overlay
    }

    /// The files as the program sees them, but for those that are in the checker.
    pub(crate) fn file_system(&self) -> LibraryFs {
        LibraryFs::new(&self.overlay, self.config.typescript.clone())
    }

    /// Reads the files of the program and follows its imports, for `oxc_angular_project`. It can
    /// be kept, and sees each later program of this session.
    pub fn host(&self) -> ProgramHost {
        ProgramHost {
            overlay: Arc::clone(&self.overlay),
            program: Arc::clone(&self.current),
            current_directory: self.config.current_directory.clone(),
            additions: Arc::clone(&self.additions),
        }
    }

    /// What the version of Angular does like the newest one.
    pub fn changes(&self) -> Changes {
        self.config.changes
    }

    /// See [`Config::guesses_root_dir`].
    pub(crate) fn guesses_root_dir(&self) -> bool {
        self.config.guesses_root_dir
    }

    /// See [`Config::given_root_dir`].
    pub(crate) fn given_root_dir(&self) -> &str {
        &self.config.given_root_dir
    }

    /// Whether there are no type-check files, as nothing is compiled ahead of time.
    pub(crate) fn is_jit(&self) -> bool {
        self.config.is_jit
    }

    /// The options of the program.
    pub fn options(&self) -> &CompilerOptions {
        &self.config.options
    }

    /// A file of the program, by its path.
    pub(crate) fn file(&self, name: &str) -> Option<P<SourceFile>> {
        self.program.files_by_path().get(&self.path(name)).copied()
    }

    pub(crate) fn path(&self, name: &str) -> Path {
        tspath::to_path(name, &self.config.current_directory, self.overlay.is_case_sensitive())
    }

    /// Whether a file is a type-check file.
    pub(crate) fn is_check_file(&self, file: P<SourceFile>) -> bool {
        self.check_files.contains_key(file.path())
    }

    /// Whether this is the path of a type-check file.
    pub(crate) fn has_check_file(&self, name: &str) -> bool {
        self.check_files.contains_key(&*self.overlay.canonical(name))
    }

    /// The files of the tsconfig.
    pub(crate) fn root_files(&self) -> &[String] {
        &self.config.command_line.parsed_config.file_names
    }

    /// What they are known by. A program can have another name for one of them.
    pub(crate) fn root_paths(&self) -> FxHashSet<Path> {
        self.root_files().iter().map(|name| self.path(name)).collect()
    }

    /// The files of the project in the order of the program, without declaration files and
    /// type-check files.
    pub fn source_files(&self) -> impl Iterator<Item = &str> {
        self.program
            .get_source_files()
            .iter()
            .filter(|&&file| !file.is_declaration_file.get() && !self.is_check_file(file))
            .map(|file| file.get().file_name())
    }

    /// The same, but for a file that only a type-check file leads to. One that is not made again yet
    /// can have the import of a file that there would be no reason for any more.
    pub(crate) fn sources_without_check_files(&self) -> Vec<String> {
        if self.check_files.is_empty() {
            return self.source_files().map(str::to_string).collect();
        }
        let graph = self.graph.get_or_init(|| FileGraph::new(self.program));
        let is_check_file = |file: &P<SourceFile>| self.is_check_file(*file);
        let kept = graph.without(is_check_file, &self.root_paths(), self.program);
        let sources = self.source_files().filter(|name| kept.contains(&self.path(name)));
        sources.map(str::to_string).collect()
    }

    /// Makes the program see new texts and files.
    ///
    /// If only texts changed and no import did, the files are replaced one after another in the
    /// program. Otherwise the program is made again, with every unchanged file as it was parsed.
    pub fn update(&mut self, changes: ProgramChanges<'_>) -> UpdateStats {
        self.forget_file_system();
        self.hold();
        let stats = self.update_held(changes);
        self.settle();
        stats
    }

    /// The same, for one who knows whether files were added or removed, and calls [`Self::hold`]
    /// and [`Self::settle`].
    pub(crate) fn update_held(&mut self, changes: ProgramChanges<'_>) -> UpdateStats {
        with_large_stack(|| self.update_here(changes))
    }

    fn update_here(&mut self, changes: ProgramChanges<'_>) -> UpdateStats {
        let mut rebuild = false;
        self.forget_files(changes.changed.iter().copied());
        let mut changed: Vec<&str> = changes.changed.to_vec();
        // One that has another case now is there under its new name.
        for &name in changes.removed_check_files {
            rebuild |= self.check_files.remove(&self.path(name)).is_some();
            self.overlay.remove(name);
        }
        for &(name, text) in changes.check_files {
            if self.overlay.set_generated(name, text) {
                changed.push(name);
            }
            let known = self.check_files.insert(self.path(name), name.to_string());
            rebuild |= known.is_none_or(|known| known != name);
        }
        let added = changes.additions.map(|additions| self.set_additions(additions));
        let added = added.unwrap_or_default();
        changed.extend(added.iter().map(String::as_str));
        if let Some(names) = changes.file_names
            && names != self.config.command_line.parsed_config.file_names
        {
            self.config.command_line.parsed_config.file_names = names.to_vec();
            rebuild = true;
        }
        self.forget_texts(changed.iter().copied());
        let paths: Vec<Path> = changed.iter().map(|name| self.path(name)).collect();

        let mut stats = UpdateStats::default();
        if rebuild || paths.len() > MAX_REPLACED_FILES {
            self.rebuild();
            stats.rebuilt = true;
            return stats;
        }
        let host = self.compiler_host();
        for path in &paths {
            let known = self.program.files_by_path().get(path);
            let program = known.map(|known| {
                // Its text can be the same.
                let options = known.parse_options().clone();
                let is_same = host.get_source_file(options) == Some(*known);
                let replace = || self.program.reuse_program(path, Arc::clone(&host), None, None);
                (!is_same).then(replace)
            });
            let program = match program {
                Some(None) => continue,
                Some(Some((program, ..))) => program,
                None => None,
            };
            let Some(program) = program else {
                self.rebuild();
                stats.rebuilt = true;
                return stats;
            };
            program.bind_source_files();
            self.free_checker();
            namespace_imports::link(program, self.config.interop);
            let old = std::mem::replace(&mut self.program, program);
            self.current.set(Some(program));
            // SAFETY: `self.program` and `self.current` were the only references that are left, as
            // the checker is gone. `program` lends it for the time of a borrow, and `&mut self` ends
            // those; no checker or node of it is kept.
            unsafe { tsrs_compiler::free_program(old) };
            self.reasons.take();
            stats.replaced += 1;
        }
        stats
    }

    /// Puts these in place of all [`Additions`], and returns the files with other ones than before.
    fn set_additions(&self, additions: &[(&str, &str)]) -> Vec<String> {
        let changed = self.additions.set_all(additions);
        self.forget_texts(changed.iter().map(String::as_str));
        changed
    }

    fn files(&self) -> Arc<dyn FS> {
        Build::files(&self.config, &self.overlay, &self.additions, &self.seen)
    }

    fn compiler_host(&self) -> Arc<dyn CompilerHost> {
        Build::host(&self.config, &self.files(), &self.cache)
    }

    /// Has to be called before the program is freed.
    fn free_checker(&mut self) {
        *self.lone_checker.get_mut().unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// Makes the program again, with the parsed files. The caller has called [`Self::hold`].
    fn rebuild(&mut self) {
        if !lock(&self.kept).is_empty()
            && let Some(before) = &mut self.before
        {
            before.keep_resolutions(self.program);
        }
        let files = self.files();
        let build = Build::new(&self.config, &self.check_files, &self.overlay, &files, &self.cache);
        self.free_checker();
        self.graph = OnceLock::new();
        let old = std::mem::replace(&mut self.program, build.program);
        self.current.set(Some(build.program));
        let old_shared =
            std::mem::replace(&mut self.shared, tsrs_compiler::shared_program_data(self.program));
        let old_regions = std::mem::replace(&mut self.regions, build.regions);
        let old_command_line =
            std::mem::replace(&mut self.command_line_region, build.command_line_region);
        // SAFETY: as in `update_here`. The programs that shared the data before `old` were freed when
        // they were replaced.
        unsafe {
            tsrs_compiler::free_program(old);
            old_shared.free();
        }
        self.reasons.take();
        drop(old_regions);
        drop(old_command_line);
        self.full_build_files = self.program.get_source_files().to_vec();
    }

    /// Frees the files that neither the program uses nor the one that [`Self::hold`] has.
    fn free_dead_files(&self) {
        let mut live: FxHashSet<usize> =
            lock(&self.cache.files).values().map(|cached| cached.file.addr()).collect();
        live.extend(self.full_build_files.iter().map(|file| file.addr()));
        live.extend(self.program.get_source_files().iter().map(|file| file.addr()));
        let before = self.before.iter().flat_map(Before::files);
        live.extend(before.map(|file| file.addr()));
        lock(&self.texts).retain(|address, _| live.contains(address));
        drop(self.cache.take_dead(&live));
    }

    /// What is wrong with the options, such as a missing file (`getOptionsDiagnostics`). Those of
    /// [`Config::removed_options`] are not among them.
    pub fn options_diagnostics(&self) -> Vec<Diagnostic> {
        if let Some(known) = &self.kept().options {
            return known.result.clone();
        }
        let found = self.explain(|| self.global_diagnostics());
        self.kept().options = Some(Found::new(None, found.clone(), |name| self.path(name)));
        found
    }

    /// The errors in the syntax of the files (`getSyntacticDiagnostics`), in the order of the
    /// program.
    pub fn syntactic_diagnostics(&self) -> Vec<Diagnostic> {
        let context = Context::default();
        with_large_stack(|| {
            self.program
                .get_source_files()
                .iter()
                .filter(|&&file| !self.is_check_file(file))
                .flat_map(|&file| {
                    let mut found = self.program.get_syntactic_diagnostics(&context, Some(file));
                    self.additions.retain_own(file, &mut found);
                    found
                })
                .map(|diagnostic| from_tsrs(&diagnostic, self))
                .collect()
        })
    }

    /// Asks each file's checker something, on all checkers at the same time. The results are in the
    /// order of `files`.
    pub(crate) fn check<T: Send + Default>(
        &self,
        files: &[P<SourceFile>],
        ask: impl Fn(&Context, &mut Checker, P<SourceFile>) -> T + Sync,
    ) -> Vec<T> {
        let context = Context::default();
        // The checkers of tsrs's fast mode know of each other.
        if files.len() <= MAX_LONE_FILES && !configure(Settings::default()).fast {
            if files.is_empty() {
                return Vec::new();
            }
            return with_large_stack(|| {
                // Not one that has panicked.
                let known = lock(&self.lone_checker).take();
                let mut checker = known.unwrap_or_else(|| {
                    self.program.bind_source_files();
                    LoneChecker::new(self.program)
                });
                let results = checker.run(|checker| {
                    files.iter().map(|&file| ask(&context, checker, file)).collect()
                });
                *lock(&self.lone_checker) = Some(checker);
                results
            });
        }
        let results: Vec<Mutex<T>> = files.iter().map(|_| Mutex::default()).collect();
        with_large_stack(|| {
            self.program.bind_source_files();
            self.program.for_each_checker_group(&context, files, |checker, index, file| {
                let result = ask(&context, checker, file);
                *lock(&results[index]) = result;
            });
        });
        results
            .into_iter()
            .map(|result| result.into_inner().unwrap_or_else(PoisonError::into_inner))
            .collect()
    }

    /// The TypeScript errors in files of the project (`getSemanticDiagnostics`), for each file.
    /// Those that are known since an earlier program are not found again.
    pub fn semantic_diagnostics(&self) -> Vec<Vec<Diagnostic>> {
        let files: Vec<P<SourceFile>> = self
            .program
            .get_source_files()
            .iter()
            .copied()
            .filter(|&file| !self.is_check_file(file))
            .collect();
        let is_asked = |file: &P<SourceFile>| {
            !self.program.skip_type_checking(*file, /* ignore_no_check */ false)
        };
        let unknown: Vec<P<SourceFile>> = {
            let kept = self.kept();
            let is_unknown = |file: &&P<SourceFile>| !kept.semantic.contains_key(file.path());
            files.iter().filter(is_unknown).copied().filter(is_asked).collect()
        };
        if self.kept().misplaced.is_none() {
            let find = || self.misplaced_check_files();
            let found = if self.is_jit() { FxHashMap::default() } else { self.explain(find) };
            self.kept().misplaced = Some(Found::new(None, found, |name| self.path(name)));
        }
        if self.kept().inclusion.is_none() {
            let found = self.explain(|| self.inclusion_diagnostics());
            self.kept().inclusion = Some(Found::new(None, found, |name| self.path(name)));
        }
        let found = self.check(&unknown, |context, checker, file| {
            let own = self.semantic_diagnostics_of(context, checker, file);
            own.iter().map(|diagnostic| self.without_check_files(diagnostic)).collect::<Vec<_>>()
        });
        let mut kept = self.kept();
        let mut others = FxHashMap::default();
        for (file, found) in unknown.into_iter().zip(found) {
            if kept.is_never_kept(self.program, file) {
                others.insert(file, found);
            } else {
                let path = file.path();
                let found = Found::new(Some(path), found, |name| self.path(name));
                kept.semantic.insert(path.clone(), found);
            }
        }
        let all = files.iter().map(|file| {
            let found = |known: &Option<Found<FxHashMap<String, Vec<Diagnostic>>>>| {
                let found = known.as_ref().and_then(|it| it.result.get(file.file_name()));
                found.cloned().unwrap_or_default()
            };
            let mut own = others.remove(file).unwrap_or_else(|| {
                kept.semantic.get(file.path()).map_or_default(|own| own.result.clone())
            });
            let inclusion = found(&kept.inclusion);
            if !inclusion.is_empty() {
                own.extend(inclusion);
                sort_and_deduplicate(&mut own);
            }
            let mut misplaced = found(&kept.misplaced);
            if misplaced.is_empty() || !is_asked(file) {
                return own;
            }
            misplaced.extend(own);
            misplaced
        });
        all.collect()
    }

    /// Asks the program why files are in it. What it makes for that is freed with it.
    fn explain<T: Send>(&self, ask: impl FnOnce() -> T + Send) -> T {
        with_large_stack(|| self.reasons.get_or_init(|| Scratch::new(64 << 10)).run(ask))
    }

    /// See [`own_errors`].
    pub(crate) fn semantic_diagnostics_of(
        &self,
        context: &Context,
        checker: &mut Checker,
        file: P<SourceFile>,
    ) -> Vec<P<tsrs_ast::Diagnostic>> {
        let mut diagnostics = own_errors(self.program, context, checker, file, self.config.interop);
        self.additions.retain_own(file, &mut diagnostics);
        for diagnostic in &mut diagnostics {
            *diagnostic = with_head(file, *diagnostic);
        }
        diagnostics
    }
}

impl SourceTexts for Session {
    fn source_text(&self, file: P<SourceFile>) -> Arc<SourceText> {
        text_of(&self.texts, file, &self.file_system())
    }

    fn typescript_version(&self) -> TypeScriptVersion {
        self.config.typescript_version
    }
}

fn text_of(
    texts: &Mutex<FxHashMap<usize, Arc<SourceText>>>,
    file: P<SourceFile>,
    files: &LibraryFs,
) -> Arc<SourceText> {
    let mut texts = lock(texts);
    let text = texts
        .entry(file.addr())
        .or_insert_with(|| Arc::new(files.text_for_errors(file.file_name(), file.text())));
    Arc::clone(text)
}

impl Drop for Session {
    /// Gives the memory of the program back.
    fn drop(&mut self) {
        self.free_checker();
        let shared =
            std::mem::replace(&mut self.shared, tsrs_compiler::shared_program_data(self.program));
        self.current.set(None);
        // SAFETY: `self` holds the only reference to the program, and no checker or node of it is
        // kept. The programs that shared the data before were freed when they were replaced.
        // `self.shared` is not used again.
        unsafe {
            tsrs_compiler::free_program(self.program);
            shared.free();
        }
        self.regions = Arc::default();
        lock(&self.cache.files).clear();
        drop(self.cache.take_dead(&FxHashSet::default()));
    }
}

/// A new program and what it owns.
struct Build {
    program: &'static Program,
    regions: Arc<ProgramRegions>,
    command_line_region: Region,
}

impl Build {
    fn new(
        config: &ProgramConfig,
        check_files: &BTreeMap<Path, String>,
        overlay: &Overlay,
        files: &Arc<dyn FS>,
        cache: &Arc<FileCache>,
    ) -> Self {
        let host = Self::host(config, files, cache);
        let references = config.reference_options.as_ref().map(|options| References {
            packages: match &config.typescript {
                Some(typescript) => Arc::new(PackageFs {
                    inner: Arc::clone(files),
                    typescript: Arc::new(typescript.with_exports(options)),
                }),
                None => Arc::clone(files),
            },
            options: options.clone(),
            current_directory: config.current_directory.clone(),
        });
        let ProgramConfig { command_line, options, interop, file_replacements, .. } = config;
        // Not a scratch region: the command line fills parts of itself when they are asked for.
        let command_line_region = Region::new(64 << 10);
        let config = {
            let _scope = command_line_region.enter();
            let mut names = command_line.parsed_config.file_names.clone();
            let known = command_line.parsed_config.file_names.iter();
            let known: FxHashSet<_> = known.map(|name| overlay.canonical(name)).collect();
            let check_files = check_files.iter().filter(|(path, _)| !known.contains(path.as_str()));
            names.extend(check_files.map(|(_, name)| name.clone()));
            let mut command_line = command_line.with_file_names(names);
            command_line.parsed_config.compiler_options = Some(P::new(options.clone()));
            P::new(command_line)
        };
        let mut options = ProgramOptions::new(config, host);
        options.checker_regions = true;
        // All that is kept of a diagnostic is copied.
        options.checker_diagnostic_regions = true;
        options.create_module_resolver =
            Some(create_module_resolver(references, file_replacements.clone(), Arc::clone(files)));
        let regions = Arc::new(ProgramRegions::default());
        options.regions = Some(Arc::clone(&regions));
        let program = tsrs_compiler::new_program(&Context::default(), options)
            .expect("a program without cancellation is always created");
        namespace_imports::link(program, *interop);
        Self { program, regions, command_line_region }
    }

    /// The files that a program is made of.
    fn files(
        config: &ProgramConfig,
        overlay: &Arc<Overlay>,
        additions: &Arc<Additions>,
        seen: &Arc<Seen>,
    ) -> Arc<dyn FS> {
        Arc::new(bundled::wrap_fs(SeenFs {
            overlay: Arc::clone(overlay),
            inner: LibraryFs::new(overlay, config.typescript.clone()),
            additions: Arc::clone(additions),
            seen: Arc::clone(seen),
        }))
    }

    fn host(
        config: &ProgramConfig,
        files: &Arc<dyn FS>,
        cache: &Arc<FileCache>,
    ) -> Arc<dyn CompilerHost> {
        let packages = config.typescript.as_ref();
        let packages = packages.map(|typescript| PackageFs {
            inner: Arc::clone(files),
            typescript: Arc::clone(typescript),
        });
        let library = config.typescript.as_ref().and_then(|it| it.library.clone());
        let inner = tsrs_compiler::new_compiler_host(
            &config.current_directory,
            Arc::clone(files),
            &library.unwrap_or_else(bundled::default_lib_path),
            None,
            None,
            None,
        );
        Arc::new(Host { inner, packages, cache: Arc::clone(cache) })
    }
}
