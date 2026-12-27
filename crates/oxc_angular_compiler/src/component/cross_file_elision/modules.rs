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

use std::borrow::Cow;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, PoisonError, RwLock};

use oxc_allocator::Allocator;
use oxc_ast::ast::{Class, Decorator, Expression, Program, PropertyKey, StringLiteral};
use oxc_ast_visit::Visit;
use oxc_parser::Parser;
use oxc_resolver::{
    PackageJson, Resolution, ResolveError, ResolveOptions, TsConfig, TsconfigDiscovery,
    TsconfigOptions, TsconfigReferences,
};
use oxc_span::SourceType;
use rustc_hash::FxHashMap;

use super::const_enums::{EnumShape, collect_enum_shape};
use super::ng_module_scope::{
    ExportNames, FileExports, ReadBindings, ReadDeclaration, collect_file_exports, in_node_modules,
    top_level_classes,
};
use super::{
    CrossFileAnalyzer, ExportInfo, FxIndexMap, dts_lookup, exports_of, is_declaration_file,
    path_text, real_path,
};
use crate::component::scope_errors::takes_arguments;
use crate::component::tsconfig_lib::property;
use crate::component::{AngularVersion, has_wrong_arguments};
use crate::directive::{
    CLASS_DECORATORS, StaticValue, TransformFunction, class_decorator_config, config_property,
};
use crate::util::file_stamp::FileStamp;
use crate::util::read_text::{Resolver, read_text};

/// The facts of the files (package and project files alike) any analyzer
/// has read, by the path the resolver gives (a real path), with the
/// [`FileStamp`] they were read at. A file whose stamp changed is read
/// again, and one that can't be read any more is forgotten.
static FILE_FACTS: LazyLock<Mutex<StampedFacts>> = LazyLock::new(Mutex::default);

#[derive(Default)]
struct StampedFacts {
    files: FxHashMap<String, (FileStamp, Arc<FileFacts>)>,
    /// How often a [`ModuleCache`] forgot some of them. What was read before
    /// the last time is not kept.
    cleared: u64,
}

/// What the analyzer reads of a file on disk, from one parse. The parse
/// itself is not kept.
#[derive(Debug)]
pub(super) struct FileFacts {
    /// Its exports, for values and type-only imports.
    pub(super) exports: FxIndexMap<String, ExportInfo>,
    /// Its exports and top-level bindings, for NgModule scopes.
    pub(super) bindings: FileExports,
    /// Its types and `const enum`s; `None` when it can't be parsed.
    pub(super) shape: Option<EnumShape>,
    /// Whether it declares a directive that has host directives or a base class.
    pub(super) leads_to_directives: bool,
    /// The names of its classes that take arguments and may have no Angular
    /// decorator: see [`may_be_undecorated`].
    pub(super) undecorated: Box<[Box<str>]>,
}

impl FileFacts {
    /// Whether the module has an `export =`, so that its exports aren't known.
    pub(super) fn is_assigned(&self) -> bool {
        self.shape.as_ref().is_some_and(|shape| shape.opaque)
    }

    /// The facts of `file`, from [`FILE_FACTS`] while it keeps its stamp, or
    /// from what `parse` makes of its text. `None` when it can't be read.
    fn read(file: &str, parse: impl FnOnce(&str) -> Self) -> Option<Arc<Self>> {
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
        let facts = Arc::new(if crate::parser::source_fits_here(&source) {
            parse(&source)
        } else {
            crate::parser::read_deep_source(&source, || Self::parse(file, &source))?
        });
        let mut known = lock();
        if known.cleared == cleared {
            known.files.insert(file.to_string(), (stamp, Arc::clone(&facts)));
        }
        Some(facts)
    }

    /// The facts of `source`, the text of `file`.
    fn parse(file: &str, source: &str) -> Self {
        let allocator = Allocator::default();
        let source_type = SourceType::from_path(file).unwrap_or_default();
        let parsed = Parser::new(&allocator, source, source_type).parse();
        Self::of(&parsed.program, parsed.fatal_error)
    }

    /// The facts of `program`. `is_broken`: whether its text can't be parsed.
    pub(super) fn of(program: &Program<'_>, is_broken: bool) -> Self {
        let bindings = collect_file_exports(program);
        let undecorated = top_level_classes(program)
            .filter(|class| may_be_undecorated(class, &bindings))
            .filter_map(|class| Some(class.id.as_ref()?.name.as_str().into()))
            .collect();
        Self {
            exports: exports_of(program),
            bindings,
            shape: (!is_broken).then(|| collect_enum_shape(program)),
            leads_to_directives: top_level_classes(program).any(leads_to_directives),
            undecorated,
        }
    }
}

/// Whether `class` has a decorator and a base class or host directives.
fn leads_to_directives(class: &Class<'_>) -> bool {
    class.decorators.iter().any(|decorator| {
        class.heritage.is_some()
            || class_decorator_config(decorator)
                .is_some_and(|config| config_property(config, "hostDirectives").is_some())
    })
}

/// Whether `class` of a file with these `bindings` has a constructor with
/// parameters, and no decorator that surely tells Angular what they are.
fn may_be_undecorated(class: &Class<'_>, bindings: &FileExports) -> bool {
    if !takes_arguments(class) {
        return false;
    }
    let mut is_decorated = false;
    let mut primary = None;
    for decorator in &class.decorators {
        let Some(name) = core_decorator(decorator, bindings) else { continue };
        is_decorated |= !has_wrong_arguments(name, decorator)
            && class_decorator_config(decorator)
                .is_none_or(|config| config_property(config, "jit").is_none());
        // Two of these are an error.
        if name != "Injectable" && primary.replace(name).is_some_and(|other| other != name) {
            return true;
        }
    }
    !is_decorated
}

/// The name of the class decorator of Angular that `decorator` is in a file
/// with these `bindings`.
fn core_decorator(decorator: &Decorator<'_>, bindings: &FileExports) -> Option<&'static str> {
    let callee = match &decorator.expression {
        Expression::CallExpression(call) => &call.callee,
        expr => expr,
    };
    let (local, member) = match callee {
        Expression::Identifier(id) => (id.name.as_str(), None),
        Expression::StaticMemberExpression(member) => match &member.object {
            Expression::Identifier(ns) => (ns.name.as_str(), Some(member.property.name)),
            _ => return None,
        },
        _ => return None,
    };
    let (module, imported) = bindings.imported(local)?;
    let name = imported.as_deref().or(member.as_ref().map(|name| name.as_str()))?;
    let mut names = CLASS_DECORATORS.iter().copied();
    names.find(|known| module == "@angular/core" && *known == name)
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
    /// See [`Modules::star_of`].
    stars: OnceLock<Box<[OnceLock<Option<FileId>>]>>,
    export_names: OnceLock<Arc<ExportNames>>,
    /// See [`Modules::starred_export`].
    starred: Found<Arc<StarredExport>>,
    /// Its classes and `const` lists that were looked at.
    declarations: Found<Arc<ReadDeclaration>>,
    /// The inputs and outputs of its directives that were looked at.
    bindings_of: Found<Arc<ReadBindings>>,
    /// The values it declares that were read, by their names: `X`, or `K.x`
    /// for a static member.
    read_values: Found<Arc<ReadValue>>,
    /// The same, `None` for unknown ones. These and the next two only for a
    /// file of a package, and what was read without one of the workspace: no
    /// edit changes them.
    values: Found<Option<StaticValue>>,
    /// Its functions that an input's `transform` names, by the same names.
    functions: Found<Option<TransformFunction>>,
    /// What its types are at runtime (see
    /// `CrossFileAnalyzer::described_type`), by their names: `NS.Alias`.
    runtime_types: Found<Option<String>>,
}

impl File {
    /// Forgets what was found out with the content of the files `changed`.
    /// This is the file `id`.
    fn evict(&mut self, id: FileId, changed: &[FileId]) {
        let declarations = self.declarations.get_mut().unwrap_or_else(PoisonError::into_inner);
        let bindings = self.bindings_of.get_mut().unwrap_or_else(PoisonError::into_inner);
        let starred = self.starred.get_mut().unwrap_or_else(PoisonError::into_inner);
        let values = self.read_values.get_mut().unwrap_or_else(PoisonError::into_inner);
        if changed.contains(&id) {
            self.facts.take();
            self.loads.take();
            self.stars.take();
            self.export_names.take();
            declarations.clear();
            bindings.clear();
            starred.clear();
            values.clear();
            return;
        }
        let is_read = |files: &FileSet| files.contains_any(changed);
        if self.export_names.get().is_some_and(|names| is_read(names.read())) {
            self.export_names.take();
        }
        declarations.retain(|_, declaration| !declaration.read().into_iter().any(is_read));
        bindings.retain(|_, bindings| !bindings.read().into_iter().any(is_read));
        starred.retain(|_, export| !is_read(&export.read));
        values.retain(|_, value| !is_read(&value.values) && !is_read(&value.read));
    }
}

/// An export that a file has of one of its `export *`s.
#[derive(Debug)]
pub(super) struct StarredExport {
    /// The file that it is written in, and how. `None` when there is none.
    pub(super) export: Option<(FileId, ExportInfo)>,
    /// The files of the workspace that tell so.
    pub(super) read: FileSet,
}

/// The value of an export, `None` for an unknown one, with the files read for it.
#[derive(Debug)]
pub(super) struct ReadValue {
    pub(super) value: Option<StaticValue>,
    pub(super) values: FileSet,
    pub(super) read: FileSet,
}

/// A hash of the last part of `path`, the same in any case.
fn name_hash(path: &str) -> u32 {
    let name = path.as_bytes().rsplit(|byte| matches!(byte, b'/' | b'\\')).next();
    name.unwrap_or_default().iter().fold(0, |hash: u32, byte| {
        (hash.rotate_left(5) ^ u32::from(byte.to_ascii_lowercase())).wrapping_mul(0x9e37_79b9)
    })
}

/// The directory that the file `path` is in.
fn directory(path: &str) -> &Path {
    let is_separator = |c: char| std::path::is_separator(c);
    match path.rsplit_once(is_separator) {
        // That of `/a` or `C:\a` ends with the separator.
        Some((dir, _)) if dir.contains(is_separator) => Path::new(dir),
        _ => Path::new(path).parent().unwrap_or(Path::new(path)),
    }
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
    find_and_keep(found, spec, || (find(), true))
}

/// [`find_once`] with a `find()` that also says whether `found` may keep the
/// value.
fn find_and_keep<T: Clone>(found: &Found<T>, spec: &str, find: impl FnOnce() -> (T, bool)) -> T {
    if let Some(known) = found.read().unwrap_or_else(PoisonError::into_inner).get(spec) {
        return known.clone();
    }
    let (value, keep) = find();
    if keep {
        found.write().unwrap_or_else(PoisonError::into_inner).insert(spec.into(), value.clone());
    }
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
    /// The [`name_hash`] of each of `files`.
    names: RwLock<Vec<u32>>,
    /// By a file: those of `files` that something is known of that was found
    /// out with its content: `export_names`, `starred`, `declarations`,
    /// `bindings_of` or `read_values`.
    readers: Mutex<Vec<FileSet>>,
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
        // Mostly no tsconfig in the options: the resolver would read it from
        // disk again. [`Self::resolve`] and [`Self::resolve_dts`] map its
        // aliases instead. Only the resolver can look for a file by the names
        // that `moduleSuffixes` give it.
        let has_suffixes = |tsconfig: &&Arc<TsConfig>| {
            let suffixes = tsconfig.compiler_options.module_suffixes.as_deref();
            suffixes.is_some_and(|suffixes| suffixes.iter().any(|suffix| !suffix.is_empty()))
        };
        let options = ResolveOptions {
            extensions: vec![".ts".into(), ".tsx".into(), ".js".into(), ".jsx".into()],
            condition_names: custom_conditions.clone(),
            tsconfig: tsconfig.as_ref().filter(has_suffixes).map(|tsconfig| {
                TsconfigDiscovery::Manual(TsconfigOptions {
                    config_file: tsconfig.path().to_path_buf(),
                    references: TsconfigReferences::Disabled,
                })
            }),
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
        // "bundler"` does for an `import`. It shares `resolver`'s cache.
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
            names: RwLock::default(),
            readers: Mutex::default(),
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
        if !in_node_modules(&path_text(dir)) {
            for candidate in self.alias_targets(spec) {
                if let Ok(resolution) = self.resolver.resolve(dir, &candidate) {
                    return Ok(resolution);
                }
            }
        }
        self.resolver.resolve(dir, spec).or_else(|error| {
            self.root_dir_targets(dir, spec)
                .find_map(|target| self.resolver.resolve(dir, target.to_str()?).ok())
                .ok_or(error)
        })
    }

    /// Where the relative `spec` from `dir` leads in the other `rootDirs` of the tsconfig, in order
    /// (TypeScript's `tryLoadModuleUsingRootDirs`).
    fn root_dir_targets(&self, dir: &Path, spec: &str) -> impl Iterator<Item = PathBuf> {
        let roots = self.root_dirs();
        let place = self.place_in_root_dirs(dir, spec);
        place.into_iter().flat_map(move |(own, inner)| {
            roots.iter().filter(move |root| *root != own).map(move |root| root.join(&inner))
        })
    }

    /// The tsconfig's `rootDirs`.
    fn root_dirs(&self) -> &[PathBuf] {
        let tsconfig = self.tsconfig.as_ref();
        tsconfig
            .and_then(|tsconfig| tsconfig.compiler_options.root_dirs.as_deref())
            .unwrap_or_default()
    }

    /// The one of the `rootDirs` that has what the relative `spec` from `dir` names, and where it
    /// is there.
    fn place_in_root_dirs(&self, dir: &Path, spec: &str) -> Option<(&PathBuf, PathBuf)> {
        let roots = if spec.starts_with('.') { self.root_dirs() } else { &[] };
        let target = roots.first().map(|_| {
            let mut target = dir.to_path_buf();
            for part in Path::new(spec).components() {
                match part {
                    Component::CurDir => {}
                    Component::ParentDir => _ = target.pop(),
                    part => target.push(part),
                }
            }
            target
        })?;
        // TypeScript compares text: `.` isn't in the root that it names, `./` is.
        let is_in =
            |root: &&PathBuf| target.starts_with(root) && (target != **root || spec.ends_with('/'));
        let root = roots.iter().filter(is_in).max_by_key(|root| root.as_os_str().len())?;
        Some((root, target.strip_prefix(root).ok()?.to_path_buf()))
    }

    /// Whether TypeScript has no module for `spec` from `dir` either when no file is found for it:
    /// `spec` is a path, the `moduleSuffixes` are known, and so are the `rootDirs`, one of which
    /// has it: `dir` can be spelled in another way than they are. A package can be declared by
    /// another file (`declare module 'pkg' {}`), and so can the files with an extension that is
    /// none of a script (`declare module '*.svg' {}`). The resolver takes a `?` for the start of a
    /// query, and finds nothing next to a package.json that is no JSON, such as one with a comment.
    pub(super) fn finds_all(&self, dir: &Path, spec: &str) -> bool {
        self.tsconfig.is_some()
            && (spec.starts_with("./") || spec.starts_with("../"))
            && !spec.contains('?')
            && (self.root_dirs().is_empty() || self.place_in_root_dirs(dir, spec).is_some())
            && spec.rsplit_once('/').is_some_and(|(_, name)| match name.rsplit_once('.') {
                Some((_, extension)) => {
                    matches!(extension, "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs")
                }
                None => !name.contains('#'),
            })
            && !matches!(self.find_source(dir, spec), Err(ResolveError::Json(_)))
    }

    /// `resolver.resolve_dts`, with the tsconfig's `paths`, `baseUrl` and `rootDirs`.
    fn resolve_dts(
        &self,
        resolver: &Resolver,
        dir: &Path,
        spec: &str,
    ) -> Result<Resolution, ResolveError> {
        // The dts resolver takes no aliases from a tsconfig, so the file it resolves from only
        // gives the directory.
        let find = |target: &Path| {
            let (from, specifier) = dts_lookup(target)?;
            resolver.resolve_dts(&from, &specifier).ok()
        };
        // `resolver` takes the path `C:/lib/a` for a package.
        if Path::new(spec).is_absolute()
            && let Some(resolution) = find(Path::new(spec))
        {
            return Ok(resolution);
        }
        let aliased = self.alias_targets(spec);
        if let Some(resolution) = aliased.iter().find_map(|target| find(Path::new(target))) {
            return Ok(resolution);
        }
        // A `#` in a path starts no fragment: `./#in/x`.
        let path = (spec.starts_with('.') && spec.contains('#')).then(|| spec.replace('#', "\0#"));
        resolver.resolve_dts(dir.join("_"), path.as_deref().unwrap_or(spec)).or_else(|error| {
            self.root_dir_targets(dir, spec).find_map(|target| find(&target)).ok_or(error)
        })
    }

    /// The file of `resolution`. TypeScript looks for a file that a package.json names with a
    /// TypeScript extension under the `moduleSuffixes` too, but takes the name that is written
    /// there (`loadFileNameFromPackageJsonField`); the resolver gives the file it found.
    fn named_by_package<'r>(&self, resolution: &'r Resolution) -> Cow<'r, Path> {
        let path = resolution.path();
        let suffixes = self
            .tsconfig
            .as_ref()
            .and_then(|tsconfig| tsconfig.compiler_options.module_suffixes.as_deref())
            .unwrap_or_default();
        let named = suffixes.iter().filter(|suffix| !suffix.is_empty()).find_map(|suffix| {
            let name = path.file_name()?.to_str()?;
            let (stem, extension) = name.rsplit_once(suffix.as_str())?;
            let extensions = [".d.ts", ".d.mts", ".d.cts", ".ts", ".tsx", ".mts", ".cts"];
            let file = path.with_file_name(format!("{stem}{extension}"));
            let is_named = extensions.contains(&extension)
                && file.is_file()
                && names_file(resolution.package_json()?, &file);
            is_named.then_some(file)
        });
        named.map_or(Cow::Borrowed(path), Cow::Owned)
    }

    /// The file `spec`, as written in `containing_file`, names as TypeScript
    /// resolves it, replaced: a declaration file or a source.
    pub(super) fn declaration(&self, containing_file: &Path, spec: &str) -> Option<PathBuf> {
        let dir = containing_file.parent().unwrap_or(containing_file);
        find_once(&self.dir(dir).declarations, spec, || {
            let resolved = self.resolve_dts(&self.dts_resolver, dir, spec).ok()?;
            Some(self.replace(&self.named_by_package(&resolved)))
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
            Some(self.id(&path_text(&self.replace(&self.named_by_package(&resolved)))))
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
        let file = Arc::new(File {
            path: path.into(),
            in_node_modules: in_node_modules(path),
            dir: self.dir(directory(path)),
            facts: OnceLock::new(),
            real: OnceLock::new(),
            loads: OnceLock::new(),
            stars: OnceLock::new(),
            export_names: OnceLock::new(),
            starred: Found::default(),
            declarations: Found::default(),
            bindings_of: Found::default(),
            read_values: Found::default(),
            values: Found::default(),
            functions: Found::default(),
            runtime_types: Found::default(),
        });
        let mut ids = self.ids.write().unwrap_or_else(PoisonError::into_inner);
        // Another thread may have added it.
        *ids.entry(path.into()).or_insert_with(|| {
            let mut files = self.files.write().unwrap_or_else(PoisonError::into_inner);
            files.push(file);
            self.names.write().unwrap_or_else(PoisonError::into_inner).push(name_hash(path));
            FileId(u32::try_from(files.len() - 1).expect("fewer than 2^32 files"))
        })
    }

    fn file(&self, id: FileId) -> Arc<File> {
        Arc::clone(&self.files.read().unwrap_or_else(PoisonError::into_inner)[id.0 as usize])
    }

    pub(super) fn path(&self, id: FileId) -> String {
        self.file(id).path.to_string()
    }

    pub(super) fn is_in_package(&self, id: FileId) -> bool {
        self.file(id).in_node_modules
    }

    /// Whether it is a `.d.ts` file.
    pub(super) fn is_declaration(&self, id: FileId) -> bool {
        is_declaration_file(Path::new(&*self.file(id).path))
    }

    /// What `file` holds. `None` when it can't be read.
    pub(super) fn facts(&self, file: FileId) -> Option<Arc<FileFacts>> {
        self.facts_or(file, FileFacts::parse)
    }

    /// [`Self::facts`], from what `parse` makes of the path and the text of
    /// the file when it is read for the first time.
    pub(super) fn facts_or(
        &self,
        file: FileId,
        parse: impl FnOnce(&str, &str) -> FileFacts,
    ) -> Option<Arc<FileFacts>> {
        let file = self.file(file);
        let read = || FileFacts::read(&file.path, |source| parse(&file.path, source));
        file.facts.get_or_init(read).clone()
    }

    /// The file that the `index`th `export *` of `file`, which has these `facts`, names: the one
    /// that `find` gives for the path of the file and the module, once for all that read it.
    pub(super) fn star_of(
        &self,
        file: FileId,
        facts: &FileFacts,
        index: usize,
        find: impl FnOnce(&str, &str) -> Option<String>,
    ) -> Option<FileId> {
        let stars = &facts.bindings.stars;
        let file = self.file(file);
        let found = file.stars.get_or_init(|| stars.iter().map(|_| OnceLock::new()).collect());
        *found[index].get_or_init(|| find(&file.path, &stars[index]).map(|path| self.id(&path)))
    }

    /// What `find` finds for `name` behind the `export *`s of `file`, once for all that look for
    /// it.
    pub(super) fn starred_export(
        &self,
        file: FileId,
        name: &str,
        find: impl FnOnce() -> StarredExport,
    ) -> Arc<StarredExport> {
        find_once(&self.file(file).starred, name, || {
            let export = find();
            self.add_reader(file, [&export.read]);
            Arc::new(export)
        })
    }

    /// Something that is known of `file` was found out with the content of the files `read`.
    fn add_reader<const N: usize>(&self, file: FileId, read: [&FileSet; N]) {
        let mut readers = self.readers.lock().unwrap_or_else(PoisonError::into_inner);
        for id in read.into_iter().flat_map(FileSet::iter) {
            let index = id.0 as usize;
            if index >= readers.len() {
                readers.resize_with(index + 1, FileSet::default);
            }
            readers[index].insert(file);
        }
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
        let loads = bindings.loads.iter().filter(|load| load.is_run);
        loads.filter_map(|load| self.types_from(file, &load.spec)).collect()
    }

    /// The names the module `file` exports, as it is on disk.
    pub(super) fn export_names(self: &Arc<Self>, id: FileId) -> Arc<ExportNames> {
        let file = self.file(id);
        let read = || {
            // An analyzer of its own records the files looked at.
            let analyzer = CrossFileAnalyzer::over(Arc::clone(self));
            let names = analyzer.inner.export_names_on_disk(&file.path);
            self.add_reader(id, [names.read()]);
            Arc::new(names)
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
        self.add_reader(file, bindings.read());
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
        self.add_reader(file, declaration.read());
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

    /// The value `name` has in `file`, once [`Self::add_read_value`] was given it.
    pub(super) fn read_value_of(&self, file: FileId, name: &str) -> Option<Arc<ReadValue>> {
        let file = self.file(file);
        let known = file.read_values.read().unwrap_or_else(PoisonError::into_inner);
        known.get(name).cloned()
    }

    /// Keep `value`, of `name` in `file` as it is on disk.
    pub(super) fn add_read_value(&self, file: FileId, name: &str, value: &Arc<ReadValue>) {
        self.add_reader(file, [&value.values, &value.read]);
        let file = self.file(file);
        let mut known = file.read_values.write().unwrap_or_else(PoisonError::into_inner);
        known.insert(name.into(), Arc::clone(value));
    }

    /// What the function `path` of `file` is to an input's `transform`, from
    /// `read()` the first time, or as long as that says not to keep it.
    pub(super) fn function_of(
        &self,
        file: FileId,
        path: &[String],
        read: impl FnOnce() -> (Option<TransformFunction>, bool),
    ) -> Option<TransformFunction> {
        find_and_keep(&self.file(file).functions, &path.join("."), read)
    }

    /// What the type `path` of `file` is at runtime, from `read()` like
    /// [`Self::function_of`].
    pub(super) fn runtime_type_of(
        &self,
        file: FileId,
        path: &[String],
        read: impl FnOnce() -> (Option<String>, bool),
    ) -> Option<String> {
        find_and_keep(&self.file(file).runtime_types, &path.join("."), read)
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

    /// The files that are the one with this [`real_path`]: that path, or one
    /// through a link or in another case.
    fn files_at(&self, real: &str) -> Vec<FileId> {
        // A link to a file has another name only in `fileReplacements`: other
        // paths come from the resolver, which reads those.
        let mut ids: Vec<FileId> = {
            let hash = name_hash(real);
            let names = self.names.read().unwrap_or_else(PoisonError::into_inner);
            let ids = (0..).map(FileId).zip(&*names);
            ids.filter(|(_, name)| **name == hash).map(|(id, _)| id).collect()
        };
        ids.extend(self.replacements.values().map(|path| self.id(&path_text(path))));
        ids.retain(|id| {
            let file = self.file(*id);
            *file.path == *real || *self.file(self.real(*id, &file)).path == *real
        });
        ids
    }

    /// Forgets what is known of the content of the files `changed`. Where
    /// modules lead does not depend on it.
    fn evict(&mut self, changed: &[FileId]) {
        let files = self.files.get_mut().unwrap_or_else(PoisonError::into_inner);
        let readers = self.readers.get_mut().unwrap_or_else(PoisonError::into_inner);
        let mut stale = FileSet::default();
        for id in changed {
            stale.insert(*id);
            if let Some(readers) = readers.get_mut(id.0 as usize) {
                stale.extend(&std::mem::take(readers));
            }
        }
        for id in stale.iter() {
            match Arc::get_mut(&mut files[id.0 as usize]) {
                Some(file) => file.evict(id, changed),
                // Only a user of the modules has one, and there is none.
                None => debug_assert!(false, "a file is in use"),
            }
        }
    }

    /// The paths of `files`, sorted, without those of packages, which are no
    /// files the build watches.
    pub(super) fn workspace_paths(&self, files: &FileSet) -> Vec<String> {
        let all = self.files.read().unwrap_or_else(PoisonError::into_inner);
        let files = files.iter().map(|id| &all[id.0 as usize]);
        sorted(files.filter(|file| !file.in_node_modules).map(|file| &*file.path).collect())
    }

    /// Whether `files` has one that no package has.
    pub(super) fn has_workspace_file(&self, files: &FileSet) -> bool {
        let all = self.files.read().unwrap_or_else(PoisonError::into_inner);
        files.iter().any(|id| !all[id.0 as usize].in_node_modules)
    }
}

/// `paths` in order. They all start with the directory of the project, so what follows that is
/// compared first.
fn sorted(paths: Vec<&str>) -> Vec<String> {
    let mut start = paths.first().copied().unwrap_or_default().as_bytes();
    for path in &paths {
        if !path.as_bytes().starts_with(start) {
            let same = start.iter().zip(path.as_bytes()).take_while(|(a, b)| a == b).count();
            start = &start[..same];
        }
    }
    let key = |path: &str| {
        let mut key = [0; 16];
        let rest = &path.as_bytes()[start.len()..];
        let len = rest.len().min(key.len());
        key[..len].copy_from_slice(&rest[..len]);
        u128::from_be_bytes(key)
    };
    let mut paths: Vec<_> = paths.into_iter().map(|path| (key(path), path)).collect();
    paths.sort_unstable();
    paths.into_iter().map(|(_, path)| path.to_string()).collect()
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
/// next, on any thread. It is believed, so the caller has to call
/// [`Self::evict`] when the content of a file changes, and [`Self::clear`]
/// when a file appears or goes away (a tsconfig is the exception: it is
/// checked for each file).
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

    /// Forget what the file at the absolute `path`, a script whose content
    /// changed, held, and what was found out with it: of the files that
    /// re-export it, of the NgModules and lists that name its classes or read
    /// its values. Where modules lead stays known.
    ///
    /// The same as [`Self::clear`] while a file is being compiled, for a file
    /// of a package, whose readers are not all known, and for one at a path
    /// with a link in it, which may be what changed.
    pub fn evict(&self, path: &Path) {
        let real = real_path(path);
        if Path::new(&real) != path || in_node_modules(&real) {
            return self.clear();
        }
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mut paths = vec![real.clone()];
        all.retain_mut(|cached| {
            let changed = cached.modules.files_at(&real);
            let others = changed.iter().map(|id| cached.modules.path(*id));
            paths.extend(others.filter(|path| *path != real));
            // A file being compiled keeps what it uses.
            let modules = Arc::get_mut(&mut cached.modules);
            modules.map(|modules| modules.evict(&changed)).is_some()
        });
        let mut known = FILE_FACTS.lock().unwrap_or_else(PoisonError::into_inner);
        for path in &paths {
            known.files.remove(path);
        }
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
#[derive(Debug, Clone, Default)]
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

    pub(super) fn is_empty(&self) -> bool {
        self.0.iter().all(|word| *word == 0)
    }

    pub(super) fn contains_any(&self, files: &[FileId]) -> bool {
        files.iter().any(|file| self.contains(*file))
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

/// Whether a field that gives the entries of `package` names `file` with its extension.
#[cold]
fn names_file(package: &PackageJson, file: &Path) -> bool {
    struct Names<'p> {
        /// `file` in the package.
        file: &'p str,
        is_named: bool,
    }
    impl<'a> Visit<'a> for Names<'_> {
        fn visit_property_key(&mut self, _: &PropertyKey<'a>) {}

        fn visit_string_literal(&mut self, literal: &StringLiteral<'a>) {
            let name = literal.value.as_str().unwrap_or_default();
            let name = name.strip_prefix("./").unwrap_or(name);
            self.is_named |= match name.split_once('*') {
                Some((start, end)) => {
                    let inner = self.file.strip_prefix(start);
                    inner.and_then(|inner| inner.strip_suffix(end)).is_some()
                }
                None => name == self.file,
            };
        }
    }
    let Ok(inner) = file.strip_prefix(package.directory()) else { return false };
    let Ok(text) = std::fs::read_to_string(package.realpath()) else { return false };
    let allocator = Allocator::default();
    let text = format!("({text}\n)");
    let Ok(json) = Parser::new(&allocator, &text, SourceType::mjs()).parse_expression() else {
        return false;
    };
    let Expression::ObjectExpression(json) = json.without_parentheses() else { return false };
    let mut names = Names { file: &path_text(inner).replace('\\', "/"), is_named: false };
    for field in ["typings", "types", "main", "exports", "imports"] {
        if let Some(value) = property(json, field) {
            names.visit_expression(value);
        }
    }
    names.is_named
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
        let read = |path| FileFacts::read(path, |source| FileFacts::parse(path, source));
        let before = read(path).unwrap();
        ModuleCache::default().clear();
        let after = read(path).unwrap();
        assert!(!Arc::ptr_eq(&before, &after), "read again");
    }

    #[test]
    fn paths_are_sorted_like_strings() {
        let long = "/p/a/very/long/way/down/";
        let one = [long.to_string() + "b.ts", long.to_string() + "a.ts"];
        let paths =
            vec!["/p/b.ts", &one[0], "/p/a.ts", "/p/a", &one[1], "/p/ä.ts", "/p/a\0b", "/p/B.ts"];
        let mut expected: Vec<_> = paths.iter().map(ToString::to_string).collect();
        expected.sort();
        assert_eq!(sorted(paths), expected);
        assert_eq!(sorted(vec!["/p/a.ts"]), ["/p/a.ts"]);
        assert!(sorted(Vec::new()).is_empty());
    }

    fn modules_of(cache: &ModuleCache) -> Arc<Modules> {
        cache.modules(None, None, None, || Modules::new(None, FxHashMap::default(), None))
    }

    fn facts_of<const N: usize>(cache: &ModuleCache, paths: [&Path; N]) -> [Arc<FileFacts>; N] {
        let modules = modules_of(cache);
        paths.map(|path| modules.facts(modules.id(path.to_str().unwrap())).unwrap())
    }

    /// The files `names` in a new directory, by the paths an event has.
    fn write<const N: usize>(names: [&str; N]) -> (tempfile::TempDir, [PathBuf; N]) {
        let dir = tempfile::TempDir::new().unwrap();
        let root = PathBuf::from(real_path(dir.path()));
        let paths = names.map(|name| {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "export const a = 1;").unwrap();
            path
        });
        (dir, paths)
    }

    #[test]
    fn an_edit_forgets_the_facts_of_the_file_only() {
        let (_dir, [a, b]) = write(["a.ts", "b.ts"]);
        let cache = ModuleCache::default();
        let before = facts_of(&cache, [&a, &b]);
        cache.evict(&a);
        let after = facts_of(&cache, [&a, &b]);
        assert!(!Arc::ptr_eq(&before[0], &after[0]), "read again");
        assert!(Arc::ptr_eq(&before[1], &after[1]), "still known");

        // A file being compiled goes on with what it has, and the next one starts anew.
        let in_use = modules_of(&cache);
        cache.evict(&a);
        assert!(!Arc::ptr_eq(&in_use, &modules_of(&cache)));
        assert!(!Arc::ptr_eq(&after[0], &facts_of(&cache, [&a])[0]));
    }

    #[test]
    #[cfg(unix)]
    fn an_edit_of_a_file_that_is_read_through_a_link() {
        let (_dir, [a, _]) = write(["real/a.ts", "real/b.ts"]);
        let link = a.parent().unwrap().with_file_name("link");
        std::os::unix::fs::symlink(a.parent().unwrap(), &link).unwrap();
        let [linked_a, linked_b] = [link.join("a.ts"), link.join("b.ts")];
        let cache = ModuleCache::default();
        let before = facts_of(&cache, [&linked_a, &linked_b]);
        cache.evict(&a);
        let after = facts_of(&cache, [&linked_a, &linked_b]);
        assert!(!Arc::ptr_eq(&before[0], &after[0]), "read again");
        assert!(Arc::ptr_eq(&before[1], &after[1]), "still known");

        // The link itself may have changed.
        cache.evict(&linked_a);
        assert!(!Arc::ptr_eq(&after[1], &facts_of(&cache, [&linked_b])[0]));
    }
}
