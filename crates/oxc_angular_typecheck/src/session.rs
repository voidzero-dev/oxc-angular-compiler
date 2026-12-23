//! A long-lived type-check session over one tsconfig: load, check, replace files, check again.
//!
//! The memory model follows tsrs's own watch mode (`tsrs_execute::watcher`, `watchmem`): every parsed file version, the
//! loader's data and every checker live in regions that are dropped once a newer program has replaced them.

use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use rustc_hash::{FxHashMap, FxHashSet};
use tsrs_ast::{Diagnostic, SourceFile, SourceFileParseOptions};
use tsrs_compiler::{
    CompilerHost, Context, Program, ProgramOptions, ProgramRegions, SharedProgramData,
};
use tsrs_core::arena::Region;
use tsrs_core::tspath::{self, Path};
use tsrs_core::{CompilerOptions, P};
use tsrs_tsoptions::{ParseConfigHost, ParsedCommandLine};
use tsrs_vfs::{FS, bundled, cachedvfs};

use crate::overlay::{Overlay, OverlayFs};

/// How the process runs its checkers. tsrs keeps these settings in process-wide state, so they are applied once.
#[derive(Clone, Copy, Debug, Default)]
pub struct Settings {
    /// The number of checkers; `None` uses tsrs's default (four, or a machine-sized number with `fast`).
    pub checkers: Option<i64>,
    /// tsrs's `--fast`.
    pub fast: bool,
}

/// Applies the process-wide part of [`Settings`]. Must run before the first [`Session`].
pub fn configure(settings: Settings) {
    if settings.fast {
        tsrs_core::fast::set_enabled(true);
        tsrs_compiler::Checker::enable_shared_results_by_default();
    }
    // Each file's tree and binder data go to the file's own region, so replacing a file can free it.
    tsrs_compiler::bind_in_file_regions();
}

#[derive(Clone, Copy)]
struct CachedFile {
    file: P<SourceFile>,
    mod_time: Option<SystemTime>,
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
        self.regions
            .lock()
            .unwrap()
            .extract_if(|address, _| !live.contains(address))
            .map(|(_, region)| region)
            .collect()
    }
}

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
        let mod_time = info.as_ref().and_then(tsrs_vfs::FileInfo::mod_time);
        if let Some(cached) = self.cache.files.lock().unwrap().get(&options.path)
            && cached.mod_time == mod_time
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
        self.cache.regions.lock().unwrap().insert(file.addr(), region);
        self.cache.files.lock().unwrap().insert(path, CachedFile { file, mod_time });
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

struct ConfigHost {
    fs: Arc<dyn FS>,
    cwd: String,
}

impl ParseConfigHost for ConfigHost {
    fn fs(&self) -> &dyn FS {
        &*self.fs
    }
    fn get_current_directory(&self) -> &str {
        &self.cwd
    }
}

/// The result of [`Session::update`].
#[derive(Clone, Copy, Debug, Default)]
pub struct UpdateStats {
    /// Files replaced in place (`Program::reuse_program`).
    pub reused: usize,
    /// Whether the program was built again from the cached files.
    pub rebuilt: bool,
}

/// A type-checked tsconfig whose files can be replaced.
pub struct Session {
    config: P<ParsedCommandLine>,
    cwd: String,
    overlay: Arc<Overlay>,
    cache: Arc<FileCache>,
    program: &'static Program,
    /// What the programs since the last full build share.
    shared: SharedProgramData,
    regions: Arc<ProgramRegions>,
    full_build_files: Vec<P<SourceFile>>,
}

impl Session {
    /// Loads `tsconfig` with the files of `overlay` as further root files.
    ///
    /// # Errors
    /// When the tsconfig cannot be read or parsed.
    pub fn open(tsconfig: &str, overlay: Arc<Overlay>, settings: Settings) -> Result<Self, String> {
        let cwd = tspath::get_directory_path(tsconfig);
        let config_fs: Arc<dyn FS> =
            Arc::new(bundled::wrap_fs(OverlayFs::new(Arc::clone(&overlay))));
        let config_host = ConfigHost { fs: config_fs, cwd: cwd.clone() };
        // As the CLI does before it loads a program that does not check declaration files.
        let (config, errors) = tsrs_compiler::worker_pool().install(|| {
            tsrs_tsoptions::get_parsed_command_line_of_config_file(
                tsconfig,
                None,
                None,
                &config_host,
                None,
            )
        });
        if let Some(error) = errors.first() {
            return Err(error.localize());
        }
        let mut config = config.ok_or_else(|| format!("cannot read {tsconfig}"))?;
        let options = config.compiler_options().ok_or("the tsconfig has no compiler options")?;
        // The checker count is an ordinary compiler option in tsrs.
        config.parsed_config.compiler_options =
            Some(P::new(CompilerOptions { checkers: settings.checkers, ..(*options).clone() }));
        if options.skip_lib_check.is_true() && tsrs_compiler::lazy_dts_allowed() {
            tsrs_compiler::enable_lazy_dts();
        }
        let mut names = config.parsed_config.file_names.clone();
        let known: FxHashSet<String> = names.iter().cloned().collect();
        let mut added: Vec<String> =
            overlay.paths().into_iter().filter(|path| !known.contains(path)).collect();
        added.sort_unstable();
        names.extend(added);
        let config = P::new(config.with_file_names(names));
        let cache = Arc::new(FileCache::default());
        let (program, regions) = Self::build(config, &cwd, &overlay, &cache);
        Ok(Self {
            config,
            cwd,
            overlay,
            cache,
            program,
            shared: tsrs_compiler::shared_program_data(program),
            regions,
            full_build_files: program.get_source_files().to_vec(),
        })
    }

    fn host(cwd: &str, overlay: &Arc<Overlay>, cache: &Arc<FileCache>) -> Arc<dyn CompilerHost> {
        // The directory cache lives as long as one program: a later one must see new files.
        let fs: Arc<dyn FS> = Arc::new(bundled::wrap_fs(cachedvfs::from(Arc::new(
            OverlayFs::new(Arc::clone(overlay)),
        ))));
        let inner = tsrs_compiler::new_compiler_host(
            cwd,
            fs,
            &bundled::default_lib_path(),
            None,
            None,
            None,
        );
        Arc::new(Host { inner, cache: Arc::clone(cache) })
    }

    fn build(
        config: P<ParsedCommandLine>,
        cwd: &str,
        overlay: &Arc<Overlay>,
        cache: &Arc<FileCache>,
    ) -> (&'static Program, Arc<ProgramRegions>) {
        let mut options = ProgramOptions::new(config, Self::host(cwd, overlay, cache));
        options.checker_regions = true;
        let regions = Arc::new(ProgramRegions::default());
        options.regions = Some(Arc::clone(&regions));
        let program = tsrs_compiler::new_program(&Context::default(), options)
            .expect("a program without cancellation is always created");
        (program, regions)
    }

    pub fn program(&self) -> &'static Program {
        self.program
    }

    pub fn overlay(&self) -> &Overlay {
        &self.overlay
    }

    /// The diagnostics of the options, then the syntax, then the types of `files`; as tsc, types only without syntax
    /// errors. Files are checked in parallel, each by the checker it is assigned to.
    pub fn diagnostics(&self, files: &[P<SourceFile>]) -> Vec<P<Diagnostic>> {
        let ctx = Context::default();
        let mut all = self.program.get_options_diagnostics();
        for &file in files {
            all.extend(self.program.get_syntactic_diagnostics(&ctx, Some(file)));
        }
        if !all.is_empty() {
            return all;
        }
        self.program.bind_source_files();
        let slots: Vec<Mutex<Vec<P<Diagnostic>>>> =
            files.iter().map(|_| Mutex::default()).collect();
        self.program.for_each_checker_group(&ctx, files, |checker, index, file| {
            *slots[index].lock().unwrap() =
                self.program.get_semantic_diagnostics_with_checker(&ctx, checker, file);
        });
        all.extend(slots.into_iter().flat_map(|slot| slot.into_inner().unwrap()));
        all.extend(self.program.get_global_diagnostics(&ctx));
        tsrs_compiler::sort_and_deduplicate_diagnostics(&all)
    }

    /// The files that are not declaration files.
    pub fn source_files(&self) -> Vec<P<SourceFile>> {
        self.program
            .get_source_files()
            .iter()
            .copied()
            .filter(|file| !file.is_declaration_file.get())
            .collect()
    }

    /// Makes the program see the current text of `changed` (absolute paths of files on disk or in the overlay).
    ///
    /// Files whose imports did not change are replaced one after another in the current program; otherwise the program is
    /// built again, which reuses every unchanged parsed file. Diagnostics and nodes of the previous program are invalid
    /// afterwards.
    pub fn update(&mut self, changed: &[&str]) -> UpdateStats {
        let mut stats = UpdateStats::default();
        let case_sensitive = self.program.use_case_sensitive_file_names();
        let host = Self::host(&self.cwd, &self.overlay, &self.cache);
        for name in changed {
            let path = tspath::to_path(name, &self.cwd, case_sensitive);
            let in_program = self.program.files_by_path().contains_key(&path);
            let program = in_program
                .then(|| self.program.reuse_program(&path, Arc::clone(&host), None, None).0)
                .flatten();
            let Some(program) = program else {
                self.rebuild();
                return UpdateStats { reused: stats.reused, rebuilt: true };
            };
            program.bind_source_files();
            let old = std::mem::replace(&mut self.program, program);
            // SAFETY: `self.program` was the only reference; no checker or diagnostic of it is held (`&mut self`).
            unsafe { tsrs_compiler::free_program(old) };
            stats.reused += 1;
        }
        self.free_dead_files();
        stats
    }

    fn rebuild(&mut self) {
        let mut names = self.config.parsed_config.file_names.clone();
        let known: FxHashSet<String> = names.iter().cloned().collect();
        names.extend(self.overlay.paths().into_iter().filter(|path| !known.contains(path)));
        self.config = P::new(self.config.with_file_names(names));
        let (program, regions) = Self::build(self.config, &self.cwd, &self.overlay, &self.cache);
        program.bind_source_files();
        let old = std::mem::replace(&mut self.program, program);
        let old_shared =
            std::mem::replace(&mut self.shared, tsrs_compiler::shared_program_data(program));
        let old_regions = std::mem::replace(&mut self.regions, regions);
        // SAFETY: as in `update`; every program that shared the data has been replaced and freed.
        unsafe {
            tsrs_compiler::free_program(old);
            old_shared.free();
        }
        drop(old_regions);
        self.full_build_files = program.get_source_files().to_vec();
        self.free_dead_files();
    }

    /// Ends the session and gives its memory back.
    ///
    /// Diagnostics and nodes of its program are invalid afterwards.
    pub fn close(self) {
        // SAFETY: `self` held the only reference to the program, and no checker of it is held.
        unsafe {
            tsrs_compiler::free_program(self.program);
            self.shared.free();
        }
        drop(self.regions);
        drop(self.cache.take_dead(&FxHashSet::default()));
    }

    fn free_dead_files(&self) {
        let mut live: FxHashSet<usize> =
            self.cache.files.lock().unwrap().values().map(|cached| cached.file.addr()).collect();
        live.extend(self.full_build_files.iter().map(|file| file.addr()));
        live.extend(self.program.get_source_files().iter().map(|file| file.addr()));
        drop(self.cache.take_dead(&live));
    }
}
