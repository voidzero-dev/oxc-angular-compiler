//! A project that is type checked, and checked again after changes.
//!
//! The counterpart of ngtsc's `ProgramDriver` (`ngtsc/program_driver`): it makes a program of the
//! tsconfig's files and the type-check files, and a new one when texts change.
//!
//! The memory model follows tsrs's own watch mode (`tsrs_execute::watcher`, `watchmem`): every
//! parsed version of a file, the loader's data and every checker live in regions that are dropped
//! once a newer program has replaced them.

use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::SystemTime;

use oxc_angular_binder::changes::Changes;
use rustc_hash::{FxHashMap, FxHashSet};
use tsrs_ast::{SourceFile, SourceFileParseOptions};
use tsrs_checker::Checker;
use tsrs_compiler::{
    CompilerHost, Context, Program, ProgramOptions, ProgramRegions, SharedProgramData,
};
use tsrs_core::arena::Region;
use tsrs_core::tspath::{self, Path};
use tsrs_core::{CompilerOptions, P};
use tsrs_tsoptions::ParsedCommandLine;
use tsrs_vfs::{FS, bundled, cachedvfs};

use crate::config::Config;
use crate::diagnostic::{Diagnostic, SourceTexts, from_tsrs};
use crate::host::{CurrentProgram, ProgramHost};
use crate::overlay::{Overlay, OverlayFs};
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
const STACK_SIZE: usize = 512 << 20;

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
}

/// Parsed files by path, and the region of each parsed version by its address.
#[derive(Default)]
struct FileCache {
    files: Mutex<FxHashMap<Path, CachedFile>>,
    regions: Mutex<FxHashMap<usize, Region>>,
}

impl FileCache {
    /// Takes the regions of the versions that are not in `live`.
    fn take_dead(&self, live: &FxHashSet<usize>) -> Vec<Region> {
        lock(&self.regions)
            .extract_if(|address, _| !live.contains(address))
            .map(|(_, region)| region)
            .collect()
    }

    fn evict(&self, path: &Path) {
        lock(&self.files).remove(path);
    }
}

/// tsrs's host, with the parsed files of earlier programs.
struct Host {
    inner: Arc<dyn CompilerHost>,
    cache: Arc<FileCache>,
}

impl CompilerHost for Host {
    fn fs(&self) -> &dyn FS {
        self.inner.fs()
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
        if let Some(cached) = lock(&self.cache.files).get(&options.path)
            && cached.modified == modified
            // A file can change its format with the `package.json` above it.
            && *cached.file.parse_options() == options
        {
            return Some(cached.file);
        }
        // Text, tree and binder data take about eight times the text (tsrs_execute watchmem.rs).
        let size = info.map_or(0, |info| usize::try_from(info.size()).unwrap_or(0));
        let first_chunk = size.saturating_mul(10).saturating_add(4 << 10).min(64 << 20);
        let region = Region::new_in_large_slabs(first_chunk);
        let path = options.path.clone();
        let file = {
            let _scope = region.enter();
            self.inner.get_source_file(options)
        };
        region.trim();
        let file = file?;
        lock(&self.cache.regions).insert(file.addr(), region);
        lock(&self.cache.files).insert(path, CachedFile { file, modified });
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

/// "Type originates at this import. A namespace-style import cannot be called or constructed …"
const TYPE_ORIGINATES_AT_THIS_IMPORT: i32 = 7038;

/// The program of a tsconfig and its type-check files.
pub struct Session {
    config: ProgramConfig,
    checkers: Option<i64>,
    /// The paths of the type-check files, which are root files too.
    check_files: std::collections::BTreeSet<String>,
    overlay: Arc<Overlay>,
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
}

/// The part of a [`Config`] that programs are made of.
struct ProgramConfig {
    command_line: ParsedCommandLine,
    options: CompilerOptions,
    current_directory: String,
    /// Whether a function that is imported with `import * as f` can be called.
    calls_namespace_imports: bool,
    /// What the version of Angular changed.
    changes: Changes,
    /// What `command_line` points to.
    _region: Region,
}

impl ProgramConfig {
    fn new(config: Config, checkers: Option<i64>, settings: Settings) -> Self {
        let Config {
            project,
            angular,
            command_line,
            mut options,
            region,
            calls_namespace_imports,
            ..
        } = config;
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
            current_directory,
            calls_namespace_imports,
            changes: angular.changes,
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
        let check_files = std::collections::BTreeSet::new();
        let build = with_large_stack(|| Build::new(&config, &check_files, &overlay, &cache));
        let current = Arc::new(CurrentProgram::default());
        current.set(Some(build.program));
        Self {
            config,
            checkers,
            check_files,
            overlay,
            cache,
            program: build.program,
            current,
            shared: tsrs_compiler::shared_program_data(build.program),
            regions: build.regions,
            command_line_region: build.command_line_region,
            full_build_files: build.program.get_source_files().to_vec(),
            texts: Mutex::default(),
        }
    }

    /// Makes the program of another tsconfig, or of the same one after a change, with every file
    /// that is as it was. There are no type-check files in it.
    ///
    /// The configuration has to be read from the [`overlay`](Self::overlay) of this session.
    pub fn reconfigure(&mut self, config: Config) {
        lock(&self.texts).clear();
        for path in std::mem::take(&mut self.check_files) {
            self.overlay.remove(&path);
        }
        let config = ProgramConfig::new(config, self.checkers, configure(Settings::default()));
        let old = std::mem::replace(&mut self.config, config);
        with_large_stack(|| self.rebuild());
        // The old program used it.
        drop(old);
    }

    /// Has files read again by the next program, whatever their times say: two edits can have the
    /// same.
    pub fn forget_files<'f>(&self, names: impl IntoIterator<Item = &'f str>) {
        names.into_iter().for_each(|name| self.cache.evict(&self.path(name)));
    }

    /// The program. Not to be kept: the next change frees it.
    pub fn program(&self) -> &Program {
        self.program
    }

    /// The file system of the program.
    pub fn overlay(&self) -> &Arc<Overlay> {
        &self.overlay
    }

    /// Reads the files of the program and follows its imports, for `oxc_angular_project`. It can
    /// be kept, and sees each later program of this session.
    pub fn host(&self) -> ProgramHost {
        ProgramHost {
            overlay: Arc::clone(&self.overlay),
            program: Arc::clone(&self.current),
            current_directory: self.config.current_directory.clone(),
        }
    }

    /// What the version of Angular does like the newest one.
    pub fn changes(&self) -> Changes {
        self.config.changes
    }

    /// The options of the program.
    pub fn options(&self) -> &CompilerOptions {
        &self.config.options
    }

    /// A file of the program, by its path.
    pub(crate) fn file(&self, name: &str) -> Option<P<SourceFile>> {
        self.program.files_by_path().get(&self.path(name)).copied()
    }

    fn path(&self, name: &str) -> Path {
        tspath::to_path(name, &self.config.current_directory, self.overlay.is_case_sensitive())
    }

    /// Whether a file is a type-check file.
    pub(crate) fn is_check_file(&self, file: P<SourceFile>) -> bool {
        self.has_check_file(file.file_name())
    }

    /// Whether this is the path of a type-check file.
    pub(crate) fn has_check_file(&self, name: &str) -> bool {
        self.check_files.contains(name)
    }

    /// The files of the tsconfig.
    pub(crate) fn root_files(&self) -> &[String] {
        &self.config.command_line.parsed_config.file_names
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

    /// Makes the program see new texts and files.
    ///
    /// If only texts changed and no import did, the files are replaced one after another in the
    /// program. Otherwise the program is made again, with every unchanged file as it was parsed.
    pub fn update(&mut self, changes: ProgramChanges<'_>) -> UpdateStats {
        with_large_stack(|| self.update_here(changes))
    }

    fn update_here(&mut self, changes: ProgramChanges<'_>) -> UpdateStats {
        lock(&self.texts).clear();
        let mut rebuild = false;
        let mut changed: Vec<&str> = changes.changed.to_vec();
        for &(path, text) in changes.check_files {
            if self.overlay.set_generated(path, text) {
                changed.push(path);
            }
            rebuild |= self.check_files.insert(path.to_string());
        }
        for &path in changes.removed_check_files {
            rebuild |= self.check_files.remove(path);
            self.overlay.remove(path);
        }
        if let Some(names) = changes.file_names
            && names != self.config.command_line.parsed_config.file_names
        {
            self.config.command_line.parsed_config.file_names = names.to_vec();
            rebuild = true;
        }
        let paths: Vec<Path> = changed.iter().map(|name| self.path(name)).collect();
        for path in &paths {
            // Two edits can have the same time.
            self.cache.evict(path);
        }

        let mut stats = UpdateStats::default();
        if rebuild || paths.len() > MAX_REPLACED_FILES {
            self.rebuild();
            stats.rebuilt = true;
            return stats;
        }
        let host = Build::host(&self.config.current_directory, &self.overlay, &self.cache);
        for path in &paths {
            let program = self
                .program
                .files_by_path()
                .contains_key(path)
                .then(|| self.program.reuse_program(path, Arc::clone(&host), None, None).0)
                .flatten();
            let Some(program) = program else {
                self.rebuild();
                stats.rebuilt = true;
                return stats;
            };
            program.bind_source_files();
            let old = std::mem::replace(&mut self.program, program);
            self.current.set(Some(program));
            // SAFETY: `self.program` and `self.current` were the only references that are left. `program` lends it for
            // the time of a borrow, and `&mut self` ends those; no checker or node of it is kept.
            unsafe { tsrs_compiler::free_program(old) };
            stats.replaced += 1;
        }
        if stats.replaced > 0 {
            self.free_dead_files();
        }
        stats
    }

    fn rebuild(&mut self) {
        let build = Build::new(&self.config, &self.check_files, &self.overlay, &self.cache);
        let old = std::mem::replace(&mut self.program, build.program);
        self.current.set(Some(build.program));
        let old_shared =
            std::mem::replace(&mut self.shared, tsrs_compiler::shared_program_data(self.program));
        let old_regions = std::mem::replace(&mut self.regions, build.regions);
        let old_command_line =
            std::mem::replace(&mut self.command_line_region, build.command_line_region);
        // SAFETY: as in `update`. The programs that shared the data before `old` were freed when
        // they were replaced.
        unsafe {
            tsrs_compiler::free_program(old);
            old_shared.free();
        }
        drop(old_regions);
        drop(old_command_line);
        self.full_build_files = self.program.get_source_files().to_vec();
        let files = self.program.files_by_path();
        lock(&self.cache.files).retain(|path, _| files.contains_key(path));
        self.free_dead_files();
    }

    fn free_dead_files(&self) {
        let mut live: FxHashSet<usize> =
            lock(&self.cache.files).values().map(|cached| cached.file.addr()).collect();
        live.extend(self.full_build_files.iter().map(|file| file.addr()));
        live.extend(self.program.get_source_files().iter().map(|file| file.addr()));
        drop(self.cache.take_dead(&live));
    }

    /// What is wrong with the options, such as a missing file (`getOptionsDiagnostics`). Those of
    /// [`Config::removed_options`] are not among them.
    pub fn options_diagnostics(&self) -> Vec<Diagnostic> {
        with_large_stack(|| self.global_diagnostics())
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
                .flat_map(|&file| self.program.get_syntactic_diagnostics(&context, Some(file)))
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
    pub fn semantic_diagnostics(&self) -> Vec<Vec<Diagnostic>> {
        let files: Vec<P<SourceFile>> = self
            .program
            .get_source_files()
            .iter()
            .copied()
            .filter(|&file| !self.is_check_file(file))
            .collect();
        let misplaced = with_large_stack(|| self.misplaced_check_files());
        self.check(&files, |context, checker, file| {
            let mut diagnostics = misplaced.get(file.file_name()).cloned().unwrap_or_default();
            let own = self.semantic_diagnostics_of(context, checker, file);
            diagnostics.extend(own.iter().map(|diagnostic| self.without_check_files(diagnostic)));
            diagnostics
        })
    }

    /// `ts.Program.getSemanticDiagnostics` for a file, in the order of the file.
    pub(crate) fn semantic_diagnostics_of(
        &self,
        context: &Context,
        checker: &mut Checker,
        file: P<SourceFile>,
    ) -> Vec<P<tsrs_ast::Diagnostic>> {
        let mut diagnostics =
            self.program.get_semantic_diagnostics_with_checker(context, checker, file);
        if self.config.calls_namespace_imports {
            // Without `esModuleInterop` the import is the function itself.
            let is_call_of_import = |diagnostic: &P<tsrs_ast::Diagnostic>| {
                let mut related = diagnostic.related_information().iter();
                related.any(|related| related.code() == TYPE_ORIGINATES_AT_THIS_IMPORT)
            };
            diagnostics.retain(|diagnostic| !is_call_of_import(diagnostic));
        }
        tsrs_compiler::sort_and_deduplicate_diagnostics(&diagnostics)
    }
}

impl SourceTexts for Session {
    fn source_text(&self, file: P<SourceFile>) -> Arc<SourceText> {
        let mut texts = lock(&self.texts);
        let text = texts
            .entry(file.addr())
            .or_insert_with(|| Arc::new(SourceText::new(file.file_name(), file.text())));
        Arc::clone(text)
    }
}

impl Drop for Session {
    /// Gives the memory of the program back.
    fn drop(&mut self) {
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
        check_files: &std::collections::BTreeSet<String>,
        overlay: &Arc<Overlay>,
        cache: &Arc<FileCache>,
    ) -> Self {
        let ProgramConfig { command_line, options, current_directory, .. } = config;
        // Not a scratch region: the command line fills parts of itself when they are asked for.
        let command_line_region = Region::new(64 << 10);
        let config = {
            let _scope = command_line_region.enter();
            let mut names = command_line.parsed_config.file_names.clone();
            let known: FxHashSet<&String> = command_line.parsed_config.file_names.iter().collect();
            names.extend(check_files.iter().filter(|name| !known.contains(name)).cloned());
            let mut command_line = command_line.with_file_names(names);
            command_line.parsed_config.compiler_options = Some(P::new(options.clone()));
            P::new(command_line)
        };
        let mut options =
            ProgramOptions::new(config, Self::host(current_directory, overlay, cache));
        options.checker_regions = true;
        let regions = Arc::new(ProgramRegions::default());
        options.regions = Some(Arc::clone(&regions));
        let program = tsrs_compiler::new_program(&Context::default(), options)
            .expect("a program without cancellation is always created");
        Self { program, regions, command_line_region }
    }

    fn host(
        current_directory: &str,
        overlay: &Arc<Overlay>,
        cache: &Arc<FileCache>,
    ) -> Arc<dyn CompilerHost> {
        // The directory cache lives as long as one program: a later one must see new files.
        let fs: Arc<dyn FS> =
            Arc::new(bundled::wrap_fs(cachedvfs::from(Arc::new(OverlayFs(Arc::clone(overlay))))));
        let inner = tsrs_compiler::new_compiler_host(
            current_directory,
            fs,
            &bundled::default_lib_path(),
            None,
            None,
            None,
        );
        Arc::new(Host { inner, cache: Arc::clone(cache) })
    }
}
