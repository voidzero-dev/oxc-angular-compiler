//! The files the analyzer reads, and where the modules they name lead.
//!
//! ```text
//! CrossFileAnalyzer (one per compiled file)
//!    │  Arc
//!    ▼
//! Modules          the resolver with its file system cache, each resolved
//!    │             `(directory, specifier)`, each file's links
//!    ▼
//! FILE_FACTS       what one parse of a file gives, for the whole process,
//!                  while the file keeps its stamp (modification time and size)
//! ```
//!
//! [`Modules`] believes what it once read or looked up: an analyzer makes
//! its own, so the next compiled file sees every change on disk. A caller
//! that knows when files change can share one between the files of a build
//! (see [`ModuleCache`]).

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, PoisonError, RwLock};

use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_resolver::{Resolution, ResolveError, ResolveOptions, Resolver, TsConfig};
use oxc_span::SourceType;
use rustc_hash::FxHashMap;

use super::const_enums::{EnumShape, enum_shape_of};
use super::ng_module_scope::{
    ExportNames, FileExports, ReadBindings, ReadDeclaration, collect_file_exports, in_node_modules,
};
use super::{CrossFileAnalyzer, ExportInfo, dts_lookup, exports_of, path_text, real_path};
use crate::component::AngularVersion;
use crate::directive::{StaticValue, TransformFunction};
use crate::util::file_stamp::FileStamp;
use crate::util::read_text::read_text;

/// The facts of the files (package and project files alike) any analyzer
/// has read, by the path the resolver gives (a real path), with the
/// [`FileStamp`] they were read at. A file whose stamp changed is read
/// again, and one that can't be read any more is forgotten.
static FILE_FACTS: LazyLock<Mutex<StampedFacts>> = LazyLock::new(Mutex::default);

#[derive(Default)]
struct StampedFacts {
    files: FxHashMap<String, (FileStamp, Arc<FileFacts>)>,
    /// How often [`ModuleCache::clear`] forgot them. What was read before the
    /// last time is not kept.
    cleared: u64,
}

/// What the analyzer reads of a file on disk, from one parse. The parse
/// itself is not kept.
#[derive(Debug)]
pub(super) struct FileFacts {
    /// Its exports, for values and type-only imports.
    pub(super) exports: FxHashMap<String, ExportInfo>,
    /// Its exports and top-level bindings, for NgModule scopes.
    pub(super) bindings: FileExports,
    /// Its types and `const enum`s; `None` when it can't be parsed.
    pub(super) shape: Option<EnumShape>,
}

impl FileFacts {
    /// The facts of `file`, from [`FILE_FACTS`] while it keeps its stamp.
    /// `None` when it can't be read.
    fn read(file: &str) -> Option<Arc<Self>> {
        let lock = || FILE_FACTS.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(stamp) = FileStamp::of(Path::new(file)) else {
            lock().files.remove(file);
            return None;
        };
        let cleared = {
            let known = lock();
            if let Some((read_at, facts)) = known.files.get(file)
                && *read_at == stamp
            {
                return Some(Arc::clone(facts));
            }
            known.cleared
        };
        // Read without the lock: another thread may read the same file too.
        let Ok(source) = read_text(file) else {
            lock().files.remove(file);
            return None;
        };
        let facts = Arc::new(crate::parser::read_source(&source, || {
            let allocator = Allocator::default();
            let source_type = SourceType::from_path(file).unwrap_or_default();
            let parsed = Parser::new(&allocator, &source, source_type).parse();
            let program = &parsed.program;
            Self {
                exports: exports_of(program),
                bindings: collect_file_exports(
                    program,
                    super::is_declaration_file(Path::new(file)),
                ),
                shape: (!parsed.fatal_error).then(|| enum_shape_of(program, source_type)),
            }
        })?);
        let mut known = lock();
        if known.cleared == cleared {
            known.files.insert(file.to_string(), (stamp, Arc::clone(&facts)));
        }
        Some(facts)
    }
}

/// A file of a [`Modules`], by its index there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct FileId(u32);

/// A file as the resolver, or a file importing it, writes its path.
struct File {
    path: Box<str>,
    in_node_modules: bool,
    /// The directory its imports are resolved from.
    dir: Arc<Dir>,
    facts: OnceLock<Option<Arc<FileFacts>>>,
    /// [`real_path`] of it.
    real: OnceLock<FileId>,
    /// The files that loading it loads (see `FileExports::loads`).
    loads: OnceLock<Option<Arc<[FileId]>>>,
    export_names: OnceLock<Arc<ExportNames>>,
    /// Its classes and `const` lists that were looked at.
    declarations: Found<Arc<ReadDeclaration>>,
    /// The inputs and outputs of its directives that were looked at.
    bindings_of: Found<Arc<ReadBindings>>,
    /// The values it declares that were read, `None` for unknown ones, by
    /// their names: `X`, or `K.x` for a static member.
    values: Found<Option<StaticValue>>,
    /// Its functions that an input's `transform` names, by the same names.
    functions: Found<Option<TransformFunction>>,
    /// What its types are at runtime (see
    /// `CrossFileAnalyzer::described_type`), by their names: `NS.Alias`.
    runtime_types: Found<Option<String>>,
}

/// A map read far more often than it is written to.
type Found<T> = RwLock<FxHashMap<Box<str>, T>>;

/// The specifiers resolved from one directory.
#[derive(Default)]
struct Dir {
    /// By [`Modules::resolve`].
    sources: Found<Option<Arc<Source>>>,
    /// By [`Modules::declaration`].
    declarations: Found<Option<PathBuf>>,
    /// By [`Modules::types_from`].
    types: Found<Option<FileId>>,
}

/// The value `found` has for `spec`, or `find()`, which it then has.
fn find_once<T: Clone>(found: &Found<T>, spec: &str, find: impl FnOnce() -> T) -> T {
    if let Some(known) = found.read().unwrap_or_else(PoisonError::into_inner).get(spec) {
        return known.clone();
    }
    let value = find();
    found.write().unwrap_or_else(PoisonError::into_inner).insert(spec.into(), value.clone());
    value
}

/// The file a specifier names, with its `?query#fragment`.
#[derive(Debug)]
pub(super) struct Source {
    /// The file read, after `fileReplacements`.
    pub(super) path: PathBuf,
    /// The file resolved to.
    pub(super) unreplaced: PathBuf,
}

/// Where modules lead under one tsconfig and set of `fileReplacements`, for one
/// Angular version.
pub(super) struct Modules {
    /// The Angular version the values of the files are evaluated for, `None`
    /// for the newest one.
    angular_version: Option<AngularVersion>,
    /// The tsconfig of the compiled file, loaded once per process (see
    /// [`super::project_tsconfig`]); `None` without one, or when it can't be
    /// read.
    tsconfig: Option<Arc<TsConfig>>,
    /// `fileReplacements`: a file a module resolves to -> the file read in
    /// its place (see [`super::CrossFileAnalyzer::with_file_replacements`]).
    replacements: FxHashMap<PathBuf, PathBuf>,
    /// Resolves modules, with `tsconfig`'s aliases: see [`Self::resolve`].
    resolver: Resolver,
    /// Resolves modules as TypeScript does (`Resolver::resolve_dts`, i.e.
    /// `ts.resolveModuleName` with `moduleResolution: "bundler"`): a module
    /// that resolves to a `.d.ts` is compiled, and the selector of a class it
    /// exports is read from the `.d.ts`, as ngtsc's `DtsMetadataReader` does.
    /// With `tsconfig`'s aliases: see [`Self::resolve_dts`].
    dts_resolver: Resolver,
    /// `dts_resolver`, reading the `types` of packages.
    types_resolver: OnceLock<Resolver>,
    dirs: RwLock<FxHashMap<Box<OsStr>, Arc<Dir>>>,
    ids: RwLock<FxHashMap<Box<str>, FileId>>,
    files: RwLock<Vec<Arc<File>>>,
}

impl Modules {
    pub(super) fn new(
        tsconfig: Option<Arc<TsConfig>>,
        replacements: FxHashMap<PathBuf, PathBuf>,
        angular_version: Option<AngularVersion>,
    ) -> Self {
        // The tsconfig's `customConditions`, which TypeScript adds to the
        // conditions of a package's `exports`.
        let custom_conditions: Vec<String> = tsconfig
            .as_ref()
            .and_then(|tsconfig| tsconfig.compiler_options.custom_conditions.clone())
            .unwrap_or_default();
        // No tsconfig in the options: the resolver would read it from disk
        // again. [`Self::resolve`] and [`Self::resolve_dts`] map its aliases
        // instead.
        let options = ResolveOptions {
            extensions: vec![".ts".into(), ".tsx".into(), ".js".into(), ".jsx".into()],
            condition_names: custom_conditions.clone(),
            ..Default::default()
        };
        // `./x.js` names `x.ts` where that exists (TypeScript's
        // `tryAddingExtensions`). `resolve_dts` does it by itself.
        let extension_alias = [
            (".js", [".ts", ".tsx", ".js", ".jsx"].as_slice()),
            (".jsx", &[".tsx", ".ts", ".jsx", ".js"]),
            (".mjs", &[".mts", ".mjs"]),
            (".cjs", &[".cts", ".cjs"]),
        ]
        .map(|(from, to)| (from.into(), to.iter().map(ToString::to_string).collect()))
        .into();
        let resolver = Resolver::new(ResolveOptions { extension_alias, ..options.clone() });
        // `resolve_dts` adds `types` to these, as `moduleResolution:
        // "bundler"` does for an `import`. No tsconfig either, so it shares
        // `resolver`'s cache.
        let condition_names =
            std::iter::once("import".to_string()).chain(custom_conditions).collect();
        let dts_resolver =
            resolver.clone_with_options(ResolveOptions { condition_names, ..options });
        Self {
            angular_version,
            tsconfig,
            replacements,
            resolver,
            dts_resolver,
            types_resolver: OnceLock::new(),
            dirs: RwLock::default(),
            ids: RwLock::default(),
            files: RwLock::default(),
        }
    }

    pub(super) fn angular_version(&self) -> Option<AngularVersion> {
        self.angular_version
    }

    pub(super) fn tsconfig(&self) -> Option<&Arc<TsConfig>> {
        self.tsconfig.as_ref()
    }

    /// The same, with nothing resolved or read yet.
    pub(super) fn emptied(&self) -> Self {
        Self::new(self.tsconfig.clone(), self.replacements.clone(), self.angular_version)
    }

    /// `path`, or the file that replaces it (see
    /// [`super::CrossFileAnalyzer::with_file_replacements`]).
    ///
    /// Looked up as written, then as a real path: an absolute specifier is
    /// no resolver's output, and the resolver keeps its base directory's
    /// spelling (a macOS `/var` link, a Windows 8.3 short name).
    pub(super) fn replace(&self, path: &Path) -> PathBuf {
        let map = &self.replacements;
        if map.is_empty() {
            return path.to_path_buf();
        }
        map.get(path)
            .or_else(|| map.get(Path::new(&real_path(path))))
            .cloned()
            .unwrap_or_else(|| path.to_path_buf())
    }

    /// Where the tsconfig's `paths` map the non-relative `spec`, in order,
    /// else where its `baseUrl` does: each is looked up as a file or
    /// directory before `spec` is looked up as a package, as TypeScript
    /// does.
    fn alias_targets(&self, spec: &str) -> Vec<String> {
        let Some(tsconfig) = &self.tsconfig else { return Vec::new() };
        if spec.starts_with('.') || Path::new(spec).is_absolute() {
            return Vec::new();
        }
        tsconfig
            .resolve_path_alias_or_base_url(spec)
            .into_iter()
            .filter_map(|target| target.into_os_string().into_string().ok())
            .collect()
    }

    /// The file `spec` names from `dir`, with the tsconfig's `paths` and
    /// `baseUrl` (not for an import in `node_modules`).
    pub(super) fn resolve(&self, dir: &Path, spec: &str) -> Option<Arc<Source>> {
        find_once(&self.dir(dir).sources, spec, || {
            let resolution = self.find_source(dir, spec).ok()?;
            let mut path = self.replace(resolution.path()).into_os_string();
            if let Some(query) = resolution.query() {
                path.push(query);
            }
            if let Some(fragment) = resolution.fragment() {
                path.push(fragment);
            }
            Some(Arc::new(Source { path: path.into(), unreplaced: resolution.full_path() }))
        })
    }

    fn find_source(&self, dir: &Path, spec: &str) -> Result<Resolution, ResolveError> {
        if !dir.components().any(|c| c.as_os_str() == "node_modules") {
            for candidate in self.alias_targets(spec) {
                if let Ok(resolution) = self.resolver.resolve(dir, &candidate) {
                    return Ok(resolution);
                }
            }
        }
        self.resolver.resolve(dir, spec)
    }

    /// `resolver.resolve_dts`, with the tsconfig's `paths` and `baseUrl`.
    fn resolve_dts(
        &self,
        resolver: &Resolver,
        dir: &Path,
        spec: &str,
    ) -> Result<Resolution, ResolveError> {
        for candidate in self.alias_targets(spec) {
            // The dts resolver has no tsconfig, so the file it resolves from
            // only gives the directory.
            let Some((from, specifier)) = dts_lookup(Path::new(&candidate)) else { continue };
            if let Ok(resolution) = resolver.resolve_dts(&from, &specifier) {
                return Ok(resolution);
            }
        }
        resolver.resolve_dts(dir.join("_"), spec)
    }

    /// The file `spec`, as written in `containing_file`, names as TypeScript
    /// resolves it, replaced: a declaration file or a source.
    pub(super) fn declaration(&self, containing_file: &Path, spec: &str) -> Option<PathBuf> {
        let dir = containing_file.parent().unwrap_or(containing_file);
        find_once(&self.dir(dir).declarations, spec, || {
            let resolved = self.resolve_dts(&self.dts_resolver, dir, spec).ok()?;
            Some(self.replace(resolved.path()))
        })
    }

    /// The file `spec`, as written in `from`, names the way TypeScript
    /// resolves it, replaced: a `.d.ts` file for a package, a `.ts` file for
    /// `./x.js`.
    pub(super) fn types_from(&self, from: FileId, spec: &str) -> Option<FileId> {
        let file = self.file(from);
        find_once(&file.dir.types, spec, || {
            let resolver = self.types_resolver.get_or_init(|| {
                // A package's `types` export, as `tsc` reads it (and the
                // tsconfig's `customConditions`, which `dts_resolver` has).
                let options = self.dts_resolver.options().clone();
                let condition_names = std::iter::once("types".to_string())
                    .chain(options.condition_names.iter().cloned())
                    .collect();
                self.dts_resolver.clone_with_options(ResolveOptions { condition_names, ..options })
            });
            let path = Path::new(&*file.path);
            let dir = path.parent().unwrap_or(path);
            let resolved = self.resolve_dts(resolver, dir, spec).ok()?;
            Some(self.id(&path_text(&self.replace(resolved.path()))))
        })
    }

    fn dir(&self, dir: &Path) -> Arc<Dir> {
        let dir = dir.as_os_str();
        if let Some(known) = self.dirs.read().unwrap_or_else(PoisonError::into_inner).get(dir) {
            return Arc::clone(known);
        }
        let mut dirs = self.dirs.write().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(dirs.entry(dir.into()).or_default())
    }

    /// The id of the file at `path`.
    pub(super) fn id(&self, path: &str) -> FileId {
        if let Some(id) = self.ids.read().unwrap_or_else(PoisonError::into_inner).get(path) {
            return *id;
        }
        let as_path = Path::new(path);
        let file = Arc::new(File {
            path: path.into(),
            in_node_modules: in_node_modules(path),
            dir: self.dir(as_path.parent().unwrap_or(as_path)),
            facts: OnceLock::new(),
            real: OnceLock::new(),
            loads: OnceLock::new(),
            export_names: OnceLock::new(),
            declarations: Found::default(),
            bindings_of: Found::default(),
            values: Found::default(),
            functions: Found::default(),
            runtime_types: Found::default(),
        });
        let mut ids = self.ids.write().unwrap_or_else(PoisonError::into_inner);
        // Another thread may have added it.
        *ids.entry(path.into()).or_insert_with(|| {
            let mut files = self.files.write().unwrap_or_else(PoisonError::into_inner);
            files.push(file);
            FileId(u32::try_from(files.len() - 1).expect("fewer than 2^32 files"))
        })
    }

    fn file(&self, id: FileId) -> Arc<File> {
        Arc::clone(&self.files.read().unwrap_or_else(PoisonError::into_inner)[id.0 as usize])
    }

    pub(super) fn path(&self, id: FileId) -> String {
        self.file(id).path.to_string()
    }

    /// What `file` holds. `None` when it can't be read.
    pub(super) fn facts(&self, file: FileId) -> Option<Arc<FileFacts>> {
        let file = self.file(file);
        file.facts.get_or_init(|| FileFacts::read(&file.path)).clone()
    }

    /// Whether loading the workspace file `from` loads `target`: whether it
    /// imports or re-exports it, directly or through other workspace files.
    /// `loads` gives the files a file loads: those of the file being
    /// compiled may differ from what is on disk. The workspace files looked
    /// at are added to `read`. `known` holds what earlier calls for `target`
    /// found; the files they looked at are in `read` already.
    pub(super) fn loads(
        &self,
        from: FileId,
        target: FileId,
        loads: &dyn Fn(FileId) -> Option<Arc<[FileId]>>,
        known: &mut Loading,
        read: &mut FileSet,
    ) -> bool {
        if known.loading.contains(from) {
            return true;
        }
        let mut seen = FileSet::default();
        let mut pending = vec![from];
        while let Some(id) = pending.pop() {
            if known.not_loading.contains(id) || !seen.insert(id) {
                continue;
            }
            let file = self.file(id);
            if file.in_node_modules {
                continue;
            }
            // A path through a tsconfig alias can be spelled differently
            // (a Windows short name, a link).
            if id == target || self.real(id, &file) == target {
                known.loading.insert(from);
                return true;
            }
            let Some(loads) = loads(id) else { continue };
            for loaded in loads.iter() {
                read.insert(*loaded);
            }
            pending.extend_from_slice(&loads);
        }
        known.not_loading.extend(&seen);
        false
    }

    /// The files that loading `file`, as it is on disk, loads.
    pub(super) fn loads_of(&self, id: FileId) -> Option<Arc<[FileId]>> {
        let file = self.file(id);
        file.loads
            .get_or_init(|| {
                let facts = self.facts(id)?;
                Some(self.resolve_loads(id, &facts.bindings))
            })
            .clone()
    }

    /// The files the specifiers `bindings` loads name from `file`.
    pub(super) fn resolve_loads(&self, file: FileId, bindings: &FileExports) -> Arc<[FileId]> {
        bindings.loads.iter().filter_map(|spec| self.types_from(file, spec)).collect()
    }

    /// The names the module `file` exports, as it is on disk.
    pub(super) fn export_names(self: &Arc<Self>, id: FileId) -> Arc<ExportNames> {
        let file = self.file(id);
        let read = || {
            // An analyzer of its own records the files looked at.
            let analyzer = CrossFileAnalyzer::over(Arc::clone(self));
            Arc::new(analyzer.inner.export_names_on_disk(&file.path))
        };
        Arc::clone(file.export_names.get_or_init(read))
    }

    /// The declaration `name` of `file`, once [`Self::add_declaration`] was
    /// given it.
    pub(super) fn declaration_of(&self, file: FileId, name: &str) -> Option<Arc<ReadDeclaration>> {
        let file = self.file(file);
        let known = file.declarations.read().unwrap_or_else(PoisonError::into_inner);
        known.get(name).cloned()
    }

    /// The bindings of the directive `name` of `file`, once [`Self::add_bindings`] was given them.
    pub(super) fn bindings_of(&self, file: FileId, name: &str) -> Option<Arc<ReadBindings>> {
        let file = self.file(file);
        let known = file.bindings_of.read().unwrap_or_else(PoisonError::into_inner);
        known.get(name).cloned()
    }

    /// Keep `bindings`, of the directive `name` of `file` as it is on disk.
    pub(super) fn add_bindings(&self, file: FileId, name: &str, bindings: &Arc<ReadBindings>) {
        let file = self.file(file);
        let mut known = file.bindings_of.write().unwrap_or_else(PoisonError::into_inner);
        known.insert(name.into(), Arc::clone(bindings));
    }

    /// Keep `declaration`, `name` of `file` as it is on disk.
    pub(super) fn add_declaration(
        &self,
        file: FileId,
        name: &str,
        declaration: &Arc<ReadDeclaration>,
    ) {
        let file = self.file(file);
        let mut known = file.declarations.write().unwrap_or_else(PoisonError::into_inner);
        known.insert(name.into(), Arc::clone(declaration));
    }

    /// The value `name` has in `file`, once [`Self::add_value`] was given it.
    pub(super) fn value_of(&self, file: FileId, name: &str) -> Option<Option<StaticValue>> {
        let file = self.file(file);
        let known = file.values.read().unwrap_or_else(PoisonError::into_inner);
        known.get(name).cloned()
    }

    /// Keep `value`, of `name` in `file` as it is on disk.
    pub(super) fn add_value(&self, file: FileId, name: &str, value: Option<&StaticValue>) {
        let file = self.file(file);
        let mut known = file.values.write().unwrap_or_else(PoisonError::into_inner);
        known.insert(name.into(), value.cloned());
    }

    /// What the function `path` of `file` is to an input's `transform`, from
    /// `read()` the first time.
    pub(super) fn function_of(
        &self,
        file: FileId,
        path: &[String],
        read: impl FnOnce() -> Option<TransformFunction>,
    ) -> Option<TransformFunction> {
        find_once(&self.file(file).functions, &path.join("."), read)
    }

    /// What the type `path` of `file` is at runtime, from `read()` the first
    /// time.
    pub(super) fn runtime_type_of(
        &self,
        file: FileId,
        path: &[String],
        read: impl FnOnce() -> Option<String>,
    ) -> Option<String> {
        find_once(&self.file(file).runtime_types, &path.join("."), read)
    }

    /// [`real_path`] of `path`.
    pub(super) fn real_path(&self, path: &str) -> String {
        let id = self.id(path);
        self.path(self.real(id, &self.file(id)))
    }

    fn real(&self, id: FileId, file: &File) -> FileId {
        *file.real.get_or_init(|| {
            let real = real_path(Path::new(&*file.path));
            if *real == *file.path { id } else { self.id(&real) }
        })
    }

    /// The paths of `files`, without those of packages, which are no files
    /// the build watches.
    pub(super) fn workspace_paths(&self, files: &FileSet) -> Vec<String> {
        let all = self.files.read().unwrap_or_else(PoisonError::into_inner);
        let files = files.iter().map(|id| &all[id.0 as usize]);
        files.filter(|file| !file.in_node_modules).map(|file| file.path.to_string()).collect()
    }
}

/// What [`Modules::loads`] found for one target.
#[derive(Debug, Default)]
pub(super) struct Loading {
    loading: FileSet,
    not_loading: FileSet,
}

/// Where modules lead and what the files they lead to hold, shared by the
/// files of one build (`TransformOptions::module_cache`).
///
/// Without one, each compiled file resolves its modules and checks the files
/// they lead to again. With one, what one file looked up is known to the
/// next, on any thread. It is believed until [`Self::clear`], so the caller
/// has to call that when a file changes, appears or goes away (a tsconfig is
/// the exception: it is checked for each file).
#[derive(Clone, Default)]
pub struct ModuleCache(Arc<Mutex<Vec<CachedModules>>>);

struct CachedModules {
    /// `TransformOptions::file_replacements`, as given.
    replacements: Option<HashMap<PathBuf, PathBuf>>,
    /// With the tsconfig these modules are for.
    modules: Arc<Modules>,
}

impl ModuleCache {
    /// Forget everything, also what was read of the files without this cache:
    /// a file can change and keep its stamp. A file being compiled keeps what
    /// it uses.
    pub fn clear(&self) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clear();
        let mut known = FILE_FACTS.lock().unwrap_or_else(PoisonError::into_inner);
        known.files.clear();
        known.cleared += 1;
    }

    /// The modules under `tsconfig` and `replacements` for `angular_version`,
    /// from `new()` the first time. A build has one of these for each of its
    /// projects.
    pub(super) fn modules(
        &self,
        tsconfig: Option<&Arc<TsConfig>>,
        replacements: Option<&HashMap<PathBuf, PathBuf>>,
        angular_version: Option<AngularVersion>,
        new: impl FnOnce() -> Modules,
    ) -> Arc<Modules> {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let known = all.iter().find(|cached| {
            let same_tsconfig = match (cached.modules.tsconfig(), tsconfig) {
                // One is loaded again when its file changes.
                (Some(cached), Some(tsconfig)) => Arc::ptr_eq(cached, tsconfig),
                (None, None) => true,
                _ => false,
            };
            same_tsconfig
                && cached.replacements.as_ref() == replacements
                && cached.modules.angular_version == angular_version
        });
        if let Some(known) = known {
            return Arc::clone(&known.modules);
        }
        let modules = Arc::new(new());
        all.push(CachedModules {
            replacements: replacements.cloned(),
            modules: Arc::clone(&modules),
        });
        modules
    }
}

impl std::fmt::Debug for ModuleCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModuleCache").finish_non_exhaustive()
    }
}

/// A set of files, one bit for each.
#[derive(Debug, Default)]
pub(super) struct FileSet(Vec<u64>);

impl FileSet {
    /// Add `file`. `false` when it was there.
    pub(super) fn insert(&mut self, file: FileId) -> bool {
        let (word, bit) = ((file.0 / 64) as usize, 1 << (file.0 % 64));
        if word >= self.0.len() {
            self.0.resize(word + 1, 0);
        }
        let new = self.0[word] & bit == 0;
        self.0[word] |= bit;
        new
    }

    pub(super) fn contains(&self, file: FileId) -> bool {
        self.0.get((file.0 / 64) as usize).is_some_and(|word| word & (1 << (file.0 % 64)) != 0)
    }

    pub(super) fn extend(&mut self, other: &Self) {
        if self.0.len() < other.0.len() {
            self.0.resize(other.0.len(), 0);
        }
        for (word, more) in self.0.iter_mut().zip(&other.0) {
            *word |= more;
        }
    }

    fn iter(&self) -> impl Iterator<Item = FileId> {
        self.0.iter().zip(0u32..).flat_map(|(&word, index)| {
            let unless_empty = |word: u64| (word != 0).then_some(word);
            // Each time without its lowest bit
            std::iter::successors(unless_empty(word), move |word| unless_empty(word & (word - 1)))
                .map(move |word| FileId(index * 64 + word.trailing_zeros()))
        })
    }
}

/// The files a search through re-exports looked at for each name, or path of
/// names, it looked for there: a cycle or a second way to a file ends.
#[derive(Debug, Default)]
pub(super) struct Searched(Vec<(Vec<String>, FileSet)>);

impl Searched {
    /// Add `path` in `file`. `false` when it was there.
    pub(super) fn insert(&mut self, file: FileId, path: &[&str]) -> bool {
        // A search looks for few names, mostly for the last one again.
        if let Some((_, files)) = self.0.iter_mut().rev().find(|(known, _)| known == path) {
            return files.insert(file);
        }
        let mut files = FileSet::default();
        files.insert(file);
        self.0.push((path.iter().map(ToString::to_string).collect(), files));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cleared_cache_forgets_the_facts_of_all_files() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("a.ts");
        std::fs::write(&path, "export const a = 1;").unwrap();
        let path = path.to_str().unwrap();
        let before = FileFacts::read(path).unwrap();
        ModuleCache::default().clear();
        let after = FileFacts::read(path).unwrap();
        assert!(!Arc::ptr_eq(&before, &after), "read again");
    }
}
