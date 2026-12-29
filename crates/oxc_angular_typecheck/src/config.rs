//! The tsconfig of a project, as ngc reads it, for a type checker of TypeScript 7.
//!
//! Ports `readConfiguration` of `compiler-cli/src/perform_compile.ts`, and of
//! `ngtsc/core/src/compiler.ts` what makes the type-checking options and checks them.
//!
//! ngc gives TypeScript the JSON of the tsconfig, not its syntax tree. So errors in options have no
//! position in the tsconfig, here as there.

use std::sync::Arc;

use oxc_angular_binder::changes::{Change, Changes};
use oxc_angular_compiler::AngularVersion;
use oxc_angular_tcb::api::{DiagnosticSeverity, TypeCheckingConfig};
use tsrs_ast::Diagnostic as TsDiagnostic;
use tsrs_core::arena::Region;
use tsrs_core::collections::OrderedMap;
use tsrs_core::tspath::{self, Path};
use tsrs_core::{
    CompilerOptions, ModuleKind, ModuleResolutionKind, P, ResolutionMode, ScriptTarget, Tristate,
    bool_to_tristate,
};
use tsrs_module::{ResolutionHost, ResolvedModule, ResolverOptions, get_conditions, new_resolver};
use tsrs_tsoptions::{CompilerOptionsValue, ParseConfigHost, ParsedCommandLine};
use tsrs_vfs::{FS, bundled};

use crate::compile::unknown_error;
use crate::config_files::{ConfigFiles, ConfigFs};
use crate::diagnostic::{
    Category, Diagnostic, MessageChain, SourceTexts, from_tsrs, message_of, ng_error_code,
    sort_and_deduplicate,
};
use crate::entry_point::find_flat_index_entry_point;
use crate::errors::{code, doc_page_base_url};
use crate::extended;
use crate::library::{InstalledTypeScript, TypeScriptVersion};
use crate::namespace_imports::Interop;
use crate::overlay::{Overlay, OverlayFs};
use crate::own_parsing::{ExtendedFile, OwnParsing};
use crate::source_text::SourceText;
use crate::used_files::UsedFiles;

/// Reads the tsconfig and the files that it extends.
pub(crate) struct ConfigHost {
    fs: ConfigFs,
    current_directory: String,
}

impl ConfigHost {
    pub(crate) fn new(fs: Arc<dyn FS>, current_directory: &str) -> Self {
        // tsrs panics on relative paths, so none may get past this.
        let current_directory = tspath::get_normalized_absolute_path(
            &tspath::normalize_slashes(current_directory),
            "/",
        );
        Self { fs: ConfigFs::new(fs), current_directory }
    }

    fn of(files: &Arc<Overlay>, current_directory: &str) -> Self {
        let fs = Arc::new(bundled::wrap_fs(OverlayFs(Arc::clone(files))));
        Self::new(fs, current_directory)
    }

    pub(crate) fn absolute_path(&self, path: &str) -> String {
        tspath::get_normalized_absolute_path(
            &tspath::normalize_slashes(path),
            &self.current_directory,
        )
    }

    /// `calcProjectFileAndBasePath`: the path of the tsconfig, for the absolute path of itself or
    /// of its directory.
    pub(crate) fn project_file(&self, project: &str) -> String {
        if self.fs.directory_exists(project) {
            tspath::combine_paths(project, &["tsconfig.json"])
        } else {
            project.to_string()
        }
    }
}

impl ParseConfigHost for ConfigHost {
    fn fs(&self) -> &dyn FS {
        &self.fs
    }
    fn get_current_directory(&self) -> &str {
        &self.current_directory
    }
}

impl ResolutionHost for ConfigHost {
    fn fs(&self) -> &dyn FS {
        &self.fs
    }
    fn get_current_directory(&self) -> &str {
        &self.current_directory
    }
}

/// `ParsedConfiguration`: the options and root files of a project.
pub struct Config {
    /// The path of the tsconfig.
    pub project: String,
    /// The options of Angular.
    pub angular: NgCompilerOptions,
    /// What is wrong with the tsconfig itself. ngc stops here if there is anything.
    pub errors: Vec<Diagnostic>,
    /// What TypeScript 6 says about options that TypeScript 7 no longer has. They are errors of
    /// the program's options.
    pub removed_options: Vec<Diagnostic>,
    pub(crate) command_line: ParsedCommandLine,
    pub(crate) options: CompilerOptions,
    /// The options as TypeScript 7 reads them, and what it says about the tsconfig.
    parsed: (CompilerOptions, Vec<Diagnostic>),
    /// Which files `include` has led to, among these.
    listed: Listed,
    files: Arc<Overlay>,
    /// The files that all this comes from.
    pub(crate) config_files: ConfigFiles,
    /// What there is in the tsconfig that only other versions of TypeScript know.
    parsing: OwnParsing,
    /// The TypeScript that a compilation next to the tsconfig would use.
    pub(crate) installed_typescript: Option<Arc<InstalledTypeScript>>,
    /// See [`references_with_modes`].
    pub(crate) reference_options: Option<CompilerOptions>,
    pub(crate) interop: Interop,
    /// Whether the `rootDir` of the options is only for finding the source of an output, see
    /// [`use_defaults_of_typescript_5`]. Then no file is outside of it.
    pub(crate) guesses_root_dir: bool,
    /// The `rootDir` as the tsconfig or the command line has it.
    pub(crate) given_root_dir: String,
    /// The directory of the `package.json` that the tsconfig belongs to.
    package_directory: Option<String>,
    /// See [`Self::toggle_change`].
    toggled: Vec<Change>,
    /// See [`DriverOptions`](crate::driver::DriverOptions), as the next one.
    pub(crate) file_replacements: Vec<(String, String)>,
    pub(crate) is_jit: bool,
    /// The directory that relative paths start at.
    pub(crate) current_directory: String,
    /// Holds the parsed files and what `command_line` points to.
    pub(crate) region: Region,
}

pub(crate) type Object = OrderedMap<String, CompilerOptionsValue>;

/// The files that `include` leads to besides those of TypeScript.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Listed {
    javascript: bool,
    /// Those of the patterns that end with `.json`.
    json: bool,
}

impl Listed {
    /// Those with these options, if `resolveJsonModule` has this default.
    fn of(options: &CompilerOptions, json: bool) -> Self {
        let json = match options.resolve_json_module {
            Tristate::Unknown => json,
            value => value.is_true(),
        };
        Self { javascript: options.get_allow_js(), json }
    }
}

impl Config {
    /// Reads the tsconfig at `project`, which can also be the path of its directory.
    ///
    /// A relative path starts at `current_directory`. Options of `existing_options` win over those
    /// of the file, like options of the command line.
    pub fn read(
        project: &str,
        current_directory: &str,
        existing_options: Option<&CompilerOptions>,
        files: &Arc<Overlay>,
    ) -> Self {
        let mut host = ConfigHost::of(files, current_directory);
        let given_project = host.absolute_path(project);
        let project = host.project_file(&given_project);
        let base_path = tspath::get_directory_path(&project);

        let region = Region::new(64 << 10);
        let installed_typescript = {
            let _scope = region.enter();
            InstalledTypeScript::find(&base_path, &host.fs)
        };
        // It also reads the packages that a tsconfig can extend.
        host.fs.set_typescript(installed_typescript.as_ref());
        let result = if project == given_project && !host.fs.file_exists(&project) {
            // Upstream asks whether it is a directory, which throws. ngc also prints the stack.
            Err(unknown_error(format!(
                "Error: ENOENT: no such file or directory, lstat '{project}'"
            )))
        } else {
            let _scope = region.enter();
            files.take_forbidden_directory();
            // As the command line of tsrs does: the matching of `include` runs on the pool.
            let result = tsrs_compiler::worker_pool()
                .install(|| read_config(&project, &base_path, existing_options, &host));
            result.and_then(|config| match files.take_forbidden_directory() {
                Some(directory) => Err(unknown_error(format!(
                    "Error: EACCES: permission denied, scandir '{directory}'"
                ))),
                None => Ok(config),
            })
        };
        let mut flags = Vec::new();
        let (command_line, angular, errors, parsing) = match result {
            Ok((mut command_line, angular, mut parsing)) => {
                flags.extend(angular.iter().filter_map(|(name, value)| {
                    let is_flag = matches!(value, CompilerOptionsValue::Bool(_));
                    let is_paths =
                        name == "paths" && matches!(value, CompilerOptionsValue::Object(_));
                    (is_flag || is_paths).then(|| (name.clone(), value.clone()))
                }));
                let angular = NgCompilerOptions::from_json(&angular);
                let errors = errors_of(&mut command_line, &mut parsing, &host);
                (command_line, angular, errors, parsing)
            }
            // No program is made after this, so what is left out does not matter.
            Err(error) => {
                let angular = NgCompilerOptions::default();
                (ParsedCommandLine::empty(), angular, vec![error], OwnParsing::default())
            }
        };
        let mut options =
            command_line.compiler_options().map_or_default(|options| (*options).clone());
        let listed = Listed::of(&options, options.get_resolve_json_module());
        // `readConfiguration` gives TypeScript the options of `angularCompilerOptions` as if they
        // were of the command line. Those that take a word or a path are no use to it like that.
        // `paths` start at the `baseUrl` or the current directory then.
        for (name, value) in &flags {
            tsrs_tsoptions::parse_compiler_options(name, value, &mut options);
        }
        if let Some(existing_options) = existing_options {
            assign_options(&mut options, existing_options);
        }
        let given_root_dir = options.root_dir.clone();
        if !given_root_dir.is_empty() {
            options.root_dir = host.absolute_path(&given_root_dir);
        }
        let has_manifest = |directory: &str| {
            let manifest = tspath::combine_paths(directory, &["package.json"]);
            host.fs.file_exists(&manifest).then(|| directory.to_string())
        };
        let package_directory = tspath::for_each_ancestor_directory(&base_path, has_manifest);
        let mut config = Self {
            project,
            angular,
            errors: Vec::new(),
            removed_options: Vec::new(),
            command_line,
            options: CompilerOptions::default(),
            parsed: (options, errors),
            listed,
            files: Arc::clone(files),
            config_files: host.fs.into_files(),
            parsing,
            installed_typescript: installed_typescript.map(Arc::new),
            reference_options: None,
            interop: Interop::new(&CompilerOptions::default()),
            guesses_root_dir: false,
            given_root_dir,
            package_directory,
            toggled: Vec::new(),
            file_replacements: Vec::new(),
            is_jit: false,
            current_directory: host.current_directory,
            region,
        };
        config.follow_typescript();
        config
    }

    /// Decides on the version of Angular whose behavior the options get. `installed` is that of
    /// `@angular/core`, which the tsconfig can override (`_angularCoreVersion`). `None` is the newest,
    /// as before a call of this.
    pub fn set_angular_version(&mut self, installed: Option<AngularVersion>) {
        let version = self.angular.angular_core_version.as_deref();
        self.angular.version = version.and_then(AngularVersion::parse).or(installed);
        self.angular.changes = self
            .toggled
            .iter()
            .fold(Changes::of(self.angular.version), |it, &change| it.toggle(change));
        self.follow_typescript();
    }

    /// Turns a change of Angular around, for the version that is set after this: tests see with it
    /// that something depends on the change.
    #[doc(hidden)]
    pub fn toggle_change(&mut self, change: Change) {
        self.toggled.push(change);
    }

    /// The compiler options, after options that TypeScript 7 does not have were replaced.
    pub fn compiler_options(&self) -> &CompilerOptions {
        &self.options
    }

    /// The `rootDir` that the tsconfig sets, or nothing.
    pub(crate) fn root_dir(&self) -> &str {
        &self.parsed.0.root_dir
    }

    /// The root files.
    pub fn file_names(&self) -> &[String] {
        self.command_line.file_names()
    }

    /// The files that all this was read from, as [`NgProgram::used_files`](crate::NgProgram::used_files)
    /// has them. That is also known if there is something wrong with the tsconfig.
    pub fn used_files(&self) -> Vec<String> {
        let mut files = UsedFiles::new(&self.files, &self.project);
        self.config_files.names().for_each(|name| {
            files.add(name);
        });
        files.into_names()
    }

    /// The directory of the tsconfig (`basePath`): what file names are printed relative to.
    pub fn base_path(&self) -> String {
        tspath::get_directory_path(&self.project)
    }

    /// The version of TypeScript that the compilation would use. If there is none next to the
    /// tsconfig, it is the newest that the version of Angular can have.
    pub(crate) fn typescript_version(&self) -> TypeScriptVersion {
        match &self.installed_typescript {
            Some(installed) => installed.version,
            None if self.angular.changes.has(Change::TypeScript6) => (6, 0),
            None => (5, 9),
        }
    }

    /// Makes a program of TypeScript 7 do what TypeScript 5 or 6 does with the options of the
    /// tsconfig: with those that 7 removed, about which 6 reports something, and with those that
    /// have other defaults.
    ///
    /// TypeScript 6 calls removed options deprecated, unless `"ignoreDeprecations": "6.0"` silences
    /// it. In TypeScript 7 they are errors, and TypeScript 5 says nothing.
    ///
    /// Not the same as there (nothing in 7 can do it): the checks for `esModuleInterop: false` and
    /// `allowSyntheticDefaultImports: false` that a default import can fail; the checks for
    /// `alwaysStrict: false`, and for iteration with `target: ES5`; and the module resolution
    /// `classic`, which does not find packages.
    fn follow_typescript(&mut self) {
        let version = self.typescript_version();
        let is_6 = version >= (6, 0);
        let mut deprecations = Deprecations::default();
        self.options.clone_from(&self.parsed.0);
        let options = &mut self.options;

        self.removed_options = self.parsing.removed_options(version);
        self.removed_options.extend(self.parsing.wrong_paths(options));
        self.guesses_root_dir = false;
        if self.parsing.is_module_none {
            // It is `UMD` to all that comes, except for its name.
            options.module = ModuleKind::UMD;
        }
        if !is_6 {
            if let Some(types) = &mut options.types
                && types.iter().any(|name| name == "*")
            {
                // The name of a package to TypeScript 5.
                types.retain(|name| name != "*");
                deprecations.other.push(no_package_of_all_types());
            }
            use_defaults_of_typescript_5(options);
            if options.root_dir.is_empty() && !options.composite.is_true() {
                self.guesses_root_dir = true;
                options.root_dir = self.package_directory.clone().unwrap_or_else(|| {
                    self.project[..tspath::get_root_length(&self.project)].to_string()
                });
            }
        }
        self.interop = Interop::new(options);
        let resolves_json = resolves_json_by_default(options, version);
        if options.resolve_json_module.is_unknown() && !resolves_json {
            options.resolve_json_module = Tristate::False;
        }
        verify_modules(options, is_6, self.parsing.is_module_none, &mut deprecations.other);

        // `verifyDeprecatedCompilerOptions`, in its order.
        if options.always_strict.is_false() {
            deprecations.add("alwaysStrict", Some("false"), false);
            options.always_strict = Tristate::Unknown;
        }
        if options.target == ScriptTarget::ES5 {
            deprecations.add("target", Some("ES5"), false);
            options.target = ScriptTarget::ES2015;
            if options.lib.is_none() && !options.no_lib.is_true() {
                options.lib = Some(LIBRARIES_OF_ES5.map(str::to_string).to_vec());
            }
        } else if options.target == ScriptTarget::NONE {
            // The default of TypeScript 6, which decides on the default `lib`.
            options.target = ScriptTarget::ES2025;
        }
        let resolution = match options.module_resolution {
            ModuleResolutionKind::NODE10 => Some(("node10", true)),
            ModuleResolutionKind::CLASSIC => Some(("classic", false)),
            _ => None,
        };
        let knows_exports = resolution.is_none() && !has_classic_resolution(options);
        if let Some(typescript) = &mut self.installed_typescript {
            Arc::make_mut(typescript).knows_exports = knows_exports;
        }
        if let Some((name, migration)) = resolution {
            deprecations.add("moduleResolution", Some(name), migration);
        }
        if !knows_exports {
            for (name, is_set) in [
                ("resolvePackageJsonExports", options.resolve_package_json_exports.is_true()),
                ("resolvePackageJsonImports", options.resolve_package_json_imports.is_true()),
                ("customConditions", options.custom_conditions.is_some()),
            ] {
                if is_set {
                    deprecations.other.push(Diagnostic::global(5098, Category::Error, format!(
                        "Option '{name}' can only be used when 'moduleResolution' is set to 'node16', 'nodenext', or 'bundler'."
                    )));
                }
            }
            options.module_resolution = ModuleResolutionKind::BUNDLER;
            // What `bundler` does beyond `node10`.
            options.resolve_package_json_exports = Tristate::False;
            options.resolve_package_json_imports = Tristate::False;
            options.custom_conditions = None;
        }
        if !options.base_url.is_empty() {
            deprecations.add("baseUrl", None, true);
            let base_url = std::mem::take(&mut options.base_url);
            resolve_against_base_url(options, &base_url);
        }
        if options.es_module_interop.is_false() {
            deprecations.add("esModuleInterop", Some("false"), false);
            options.es_module_interop = Tristate::Unknown;
        }
        if options.allow_synthetic_default_imports.is_false() {
            deprecations.add("allowSyntheticDefaultImports", Some("false"), false);
            options.allow_synthetic_default_imports = Tristate::Unknown;
        }
        if !options.out_file.is_empty() {
            deprecations.add("outFile", None, false);
            if !matches!(options.module, ModuleKind::NONE | ModuleKind::AMD | ModuleKind::SYSTEM)
                && !options.emit_declaration_only.is_true()
                && self.parsed.0.module != ModuleKind::NONE
            {
                deprecations.other.push(Diagnostic::global(
                    6082,
                    Category::Error,
                    "Only 'amd' and 'system' modules are supported alongside --outFile.",
                ));
            }
            options.out_file.clear();
        }
        let module = match options.module {
            ModuleKind::AMD => Some("AMD"),
            ModuleKind::UMD if self.parsing.is_module_none => Some("None"),
            ModuleKind::UMD => Some("UMD"),
            ModuleKind::SYSTEM => Some("System"),
            _ => None,
        };
        if let Some(name) = module {
            deprecations.add("module", Some(name), false);
            options.module = ModuleKind::ES_NEXT;
            if options.module_resolution == ModuleResolutionKind::UNKNOWN {
                options.module_resolution = ModuleResolutionKind::BUNDLER;
            }
        }
        if !options.downlevel_iteration.is_unknown() {
            deprecations.add("downlevelIteration", None, false);
            options.downlevel_iteration = Tristate::Unknown;
        }

        if let Some(typescript) = &mut self.installed_typescript {
            Arc::make_mut(typescript).conditions = get_conditions(options, ResolutionMode::NONE);
        }
        self.reference_options =
            (version < (7, 0)).then(|| references_with_modes(options, knows_exports)).flatten();

        let ignored = std::mem::take(&mut options.ignore_deprecations);
        self.removed_options.extend(deprecations.report(&ignored, is_6));
        sort_and_deduplicate(&mut self.removed_options);

        // `include` was followed with the defaults of TypeScript 7.
        let listed = if self.angular.changes.has(Change::FilesWithoutAngularOptions) {
            let options = self.command_line.compiler_options();
            options.map(|options| Listed::of(&options, resolves_json))
        } else {
            Some(Listed::of(&self.parsed.0, resolves_json))
        };
        if let Some(listed) = listed
            && !self.has_listed(listed)
        {
            self.list(listed);
        }
        self.errors.clone_from(&self.parsed.1);
        self.parsing.follow(version, &mut self.errors);
    }

    /// Whether the files are those that TypeScript would find.
    fn has_listed(&self, listed: Listed) -> bool {
        let without_json = Listed { json: false, ..self.listed };
        listed == self.listed
            || listed == without_json && {
                let found = self.file_names().iter().skip(self.command_line.literal_file_names_len);
                !found.map(String::as_str).any(|name| tspath::file_extension_is(name, ".json"))
            }
    }

    /// Follows `include` again.
    fn list(&mut self, listed: Listed) {
        let mut host = ConfigHost::of(&self.files, &self.current_directory);
        host.fs.set_typescript(self.installed_typescript.as_deref());
        let options = CompilerOptions {
            allow_js: bool_to_tristate(listed.javascript),
            resolve_json_module: bool_to_tristate(listed.json),
            ..CompilerOptions::default()
        };
        let _scope = self.region.enter();
        let base_path = self.base_path();
        let result = tsrs_compiler::worker_pool()
            .install(|| read_config(&self.project, &base_path, Some(&options), &host));
        // What may not be read was reported the first time.
        self.files.take_forbidden_directory();
        let Ok((mut command_line, _, mut parsing)) = result else { return };
        self.listed = listed;
        self.parsed.1 = errors_of(&mut command_line, &mut parsing, &host);
        self.command_line.literal_file_names_len = command_line.literal_file_names_len;
        self.command_line.parsed_config.file_names = command_line.parsed_config.file_names;
    }
}

/// The error about `moduleResolution: bundler` for modules of a kind that no bundler knows. All of
/// them are found here, since `bundler` also stands for other kinds of module resolution.
pub(crate) const BUNDLER_FOR_OTHER_MODULES: i32 = 5095;

/// What `lib.d.ts` refers to, the default for `target: ES5`. No value of `lib` has that name.
const LIBRARIES_OF_ES5: [&str; 4] =
    ["lib.es5.d.ts", "lib.dom.d.ts", "lib.webworker.importscripts.d.ts", "lib.scripthost.d.ts"];

/// Names of removed options, for a program that TypeScript 6 would have accepted.
#[derive(Default)]
struct Deprecations {
    /// The option, its value if that is what is deprecated, and whether there is a page about it.
    options: Vec<(&'static str, Option<&'static str>, bool)>,
    /// Errors that go with an option.
    other: Vec<Diagnostic>,
}

impl Deprecations {
    fn add(&mut self, name: &'static str, value: Option<&'static str>, migration: bool) {
        self.options.push((name, value, migration));
    }

    /// `checkDeprecations("6.0", "7.0", …)` with `getIgnoreDeprecationsVersion`.
    fn report(mut self, ignore_deprecations: &str, is_6: bool) -> Vec<Diagnostic> {
        if !(matches!(ignore_deprecations, "" | "5.0") || is_6 && ignore_deprecations == "6.0") {
            self.other.push(Diagnostic::global(
                5103,
                Category::Error,
                "Invalid value for '--ignoreDeprecations'.",
            ));
        }
        if !is_6 || ignore_deprecations == "6.0" {
            return self.other;
        }
        let silence = "will stop functioning in TypeScript 7.0. Specify compilerOption '\"ignoreDeprecations\": \"6.0\"' to silence this error.";
        self.other.extend(self.options.into_iter().map(|(name, value, migration)| {
            let (code, text) = match value {
                None => (5101, format!("Option '{name}' is deprecated and {silence}")),
                Some(value) => {
                    (5107, format!("Option '{name}={value}' is deprecated and {silence}"))
                }
            };
            let next = migration
                .then(|| "Visit https://aka.ms/ts6 for migration information.".into())
                .into_iter()
                .collect();
            Diagnostic::global(code, Category::Error, MessageChain { text, next })
        }));
        self.other
    }
}

/// Sets the options that are not set to what they are by default in TypeScript 5, if that is
/// something else than in TypeScript 7.
fn use_defaults_of_typescript_5(options: &mut CompilerOptions) {
    let set_default = |option: &mut Tristate, value: bool| {
        if option.is_unknown() {
            *option = bool_to_tristate(value);
        }
    };
    // `_computedOptions`
    if options.target == ScriptTarget::NONE {
        options.target = match options.module {
            ModuleKind::NODE16 | ModuleKind::NODE18 => ScriptTarget::ES2022,
            ModuleKind::NODE20 => ScriptTarget::ES2023,
            ModuleKind::NODE_NEXT => ScriptTarget::ES_NEXT,
            _ => ScriptTarget::ES5,
        };
    }
    if options.module == ModuleKind::NONE {
        options.module = if options.target >= ScriptTarget::ES2015 {
            ModuleKind::ES2015
        } else {
            ModuleKind::COMMON_JS
        };
    }
    let is_node_or_preserve = (ModuleKind::NODE16..=ModuleKind::PRESERVE).contains(&options.module);
    if options.module_resolution == ModuleResolutionKind::UNKNOWN && !is_node_or_preserve {
        options.module_resolution = if options.module == ModuleKind::COMMON_JS {
            ModuleResolutionKind::NODE10
        } else {
            ModuleResolutionKind::CLASSIC
        };
    }
    set_default(&mut options.es_module_interop, is_node_or_preserve);
    set_default(&mut options.strict, false);
    set_default(&mut options.no_unchecked_side_effect_imports, false);
    set_default(&mut options.lib_replacement, true);
    options.types.get_or_insert_with(|| vec!["*".to_string()]);
}

/// The error of TypeScript 5 about `"types": ["*"]`.
fn no_package_of_all_types() -> Diagnostic {
    let reason = "Entry point of type library '*' specified in compilerOptions".into();
    let text = "The file is in the program because:".to_string();
    let reasons = MessageChain { text, next: vec![reason] };
    let text = "Cannot find type definition file for '*'.".to_string();
    Diagnostic::global(2688, Category::Error, MessageChain { text, next: vec![reasons] })
}

/// The options for a `/// <reference types>` with a `resolution-mode`, if imports are resolved with
/// others. TypeScript 5 and 6 follow the `exports` of a package for it whatever the options say
/// (`resolveTypeReferenceDirective`), 7 only if it does so for imports.
fn references_with_modes(
    options: &CompilerOptions,
    knows_exports: bool,
) -> Option<CompilerOptions> {
    let is_other = options.module_resolution == ModuleResolutionKind::BUNDLER
        && options.resolve_package_json_exports.is_false();
    is_other.then(|| {
        let mut options = options.clone();
        options.resolve_package_json_exports = Tristate::Unknown;
        options.resolve_package_json_imports = Tristate::Unknown;
        if !knows_exports {
            // Unlike `bundler`, `node10` and `classic` have this condition.
            options.custom_conditions = Some(vec!["node".to_string()]);
        }
        options
    })
}

/// Whether the module resolution is `classic`. The options have the other defaults of TypeScript 5
/// already.
fn has_classic_resolution(options: &CompilerOptions) -> bool {
    match options.module_resolution {
        ModuleResolutionKind::CLASSIC => true,
        ModuleResolutionKind::UNKNOWN => {
            matches!(options.module, ModuleKind::AMD | ModuleKind::UMD | ModuleKind::SYSTEM)
        }
        _ => false,
    }
}

/// What `resolveJsonModule` is if nobody sets it, in TypeScript 5 or 6. The options have the other
/// defaults of TypeScript 5 already.
fn resolves_json_by_default(options: &CompilerOptions, version: TypeScriptVersion) -> bool {
    let module = options.module;
    if matches!(module, ModuleKind::NODE20 | ModuleKind::NODE_NEXT) && version >= (5, 9) {
        return true;
    }
    match options.module_resolution {
        ModuleResolutionKind::BUNDLER => true,
        ModuleResolutionKind::UNKNOWN => {
            !has_classic_resolution(options)
                && !(ModuleKind::NODE16..=ModuleKind::NODE_NEXT).contains(&module)
        }
        _ => false,
    }
}

/// What `verifyCompilerOptions` says about the module kind, `outFile` and other options, where
/// TypeScript 7 does not know the module kind or `outFile`, or allows more.
fn verify_modules(
    options: &CompilerOptions,
    is_6: bool,
    is_none: bool,
    errors: &mut Vec<Diagnostic>,
) {
    let mut add = |code, text: &str| errors.push(Diagnostic::global(code, Category::Error, text));
    let module = options.module;
    let is_isolated = options.isolated_modules.is_true();
    if !options.out_file.is_empty() {
        let isolated = if options.verbatim_module_syntax.is_true() {
            Some("verbatimModuleSyntax")
        } else {
            is_isolated.then_some("isolatedModules")
        };
        if let Some(name) = isolated {
            let text = format!("Option 'outFile' cannot be specified with option '{name}'.");
            add(5053, &text);
        }
        if !options.declaration_dir.is_empty() {
            add(5053, "Option 'declarationDir' cannot be specified with option 'outFile'.");
        }
    }
    if is_isolated && is_none && options.target == ScriptTarget::ES5 {
        add(
            5047,
            "Option 'isolatedModules' can only be used when either option '--module' is provided or option 'target' is 'ES2015' or higher.",
        );
    }
    if !options.resolve_json_module.is_false() {
        if has_classic_resolution(options) {
            add(
                5070,
                "Option '--resolveJsonModule' cannot be specified when 'moduleResolution' is set to 'classic'.",
            );
        } else if matches!(module, ModuleKind::UMD | ModuleKind::SYSTEM) {
            add(
                5071,
                "Option '--resolveJsonModule' cannot be specified when 'module' is set to 'none', 'system', or 'umd'.",
            );
        }
    }
    if options.verbatim_module_syntax.is_true()
        && matches!(module, ModuleKind::AMD | ModuleKind::UMD | ModuleKind::SYSTEM)
        && !is_none
    {
        add(
            5105,
            "Option 'verbatimModuleSyntax' cannot be used when 'module' is set to 'UMD', 'AMD', or 'System'.",
        );
    }
    let bundles = match module {
        // The default of TypeScript 6 is one of the next.
        ModuleKind::NONE | ModuleKind::PRESERVE => true,
        ModuleKind::COMMON_JS => is_6,
        _ => (ModuleKind::ES2015..=ModuleKind::ES_NEXT).contains(&module),
    };
    if options.module_resolution == ModuleResolutionKind::BUNDLER && !bundles {
        let kinds = if is_6 {
            "'preserve', 'commonjs', or 'es2015' or later"
        } else {
            "'preserve' or to 'es2015' or later"
        };
        add(
            BUNDLER_FOR_OTHER_MODULES,
            &format!("Option 'bundler' can only be used when 'module' is set to {kinds}."),
        );
    }
}

/// Writes `baseUrl` into `paths`, which is all that is left of it in TypeScript 7.
///
/// `paths` start at `baseUrl`, and a name that no pattern matches is looked up there before it is
/// looked up in `node_modules`.
fn resolve_against_base_url(options: &mut CompilerOptions, base_url: &str) {
    let mut paths = options.paths.as_deref().cloned().unwrap_or_default();
    for substitutions in paths.values_mut().flatten() {
        for substitution in substitutions {
            *substitution = tspath::get_normalized_absolute_path(substitution, base_url);
        }
    }
    paths
        .entry("*".to_string())
        .or_insert_with(|| Some(vec![tspath::combine_paths(base_url, &["*"])]));
    options.paths = Some(Arc::new(paths));
    options.paths_base_path = base_url.to_string();
}

/// `Object.assign(options, source)`, where an option that has its default value is one that is not
/// there.
fn assign_options(options: &mut CompilerOptions, source: &CompilerOptions) {
    fn assign<T: Clone + Default + PartialEq>(option: &mut T, source: &T) {
        if *source != T::default() {
            option.clone_from(source);
        }
    }
    macro_rules! assign_all {
        ($($field:ident: $name:literal,)*) => {
            $(assign(&mut options.$field, &source.$field);)*
        };
    }
    tsrs_tsoptions::for_each_compiler_options_field!(assign_all);
}

/// ngc gives TypeScript no source file for the tsconfig, so an error in it has no place. Only an
/// error in the syntax of the JSON has one; see [`read_config_file`].
pub(crate) fn without_place(error: &TsDiagnostic) -> Diagnostic {
    Diagnostic::global(error.code(), error.category().into(), message_of(error))
}

/// Takes the errors out of what [`read_config`] returns. Those in a file that the tsconfig extends
/// have a place.
fn errors_of(
    command_line: &mut ParsedCommandLine,
    parsing: &mut OwnParsing,
    host: &ConfigHost,
) -> Vec<Diagnostic> {
    let errors = std::mem::take(&mut command_line.errors);
    let mut errors = errors.iter().map(|error| from_tsrs(error, &ConfigTexts(host))).collect();
    parsing.apply(&mut errors);
    errors
}

fn read_config(
    project: &str,
    base_path: &str,
    existing_options: Option<&CompilerOptions>,
    host: &ConfigHost,
) -> Result<(ParsedCommandLine, Object, OwnParsing), Diagnostic> {
    let config = read_config_file(project, host)?;
    let mut parsing = OwnParsing::default();
    let angular = config.as_object().map_or_default(|config| {
        read_angular_compiler_options(project, config, None, host, &mut Vec::new(), &mut parsing)
    });
    let mut command_line = tsrs_tsoptions::parse_json_config_file_content(
        config,
        host,
        base_path,
        existing_options,
        project,
        &[],
        None,
    );
    // TypeScript does not say that nothing is included if there is a member for `files`, even one that
    // is `null`, which was renamed.
    let is_no_input = |error: &P<TsDiagnostic>| error.code() == 18003;
    if command_line.errors.iter().any(is_no_input)
        && let Some(text) = host.fs.text(project)
        && let (CompilerOptionsValue::Object(config), _) = parse_config_text(project, &text, host)
        && config.contains_key("files")
    {
        command_line.errors.retain(|error| !is_no_input(error));
    }
    // ngc does not pass `references` to the program: an import of a referenced project leads to
    // whatever file is there.
    command_line.parsed_config.project_references = Vec::new();
    Ok((command_line, angular, parsing))
}

pub(crate) fn cannot_read_file(path: &str) -> Diagnostic {
    // The second part is the message of Node.
    let is_forbidden = std::fs::File::open(path)
        .is_err_and(|error| error.kind() == std::io::ErrorKind::PermissionDenied);
    let reason = if is_forbidden {
        "EACCES: permission denied"
    } else {
        "ENOENT: no such file or directory"
    };
    let text = format!("Cannot read file '{path}': {reason}, open '{path}'.");
    Diagnostic::global(5012, Category::Error, text)
}

/// `ts.readConfigFile`.
fn read_config_file(path: &str, host: &ConfigHost) -> Result<CompilerOptionsValue, Diagnostic> {
    let Some(text) = host.fs.read_file(path) else {
        return Err(cannot_read_file(path));
    };
    let (config, errors) = parse_config_text(path, &text, host);
    match errors.first() {
        Some(error) => Err(from_tsrs(error, &ConfigTexts(host))),
        None => Ok(config),
    }
}

fn parse_config_text(
    path: &str,
    text: &str,
    host: &ConfigHost,
) -> (CompilerOptionsValue, Vec<P<TsDiagnostic>>) {
    let key = tspath::to_path(path, "", host.fs.use_case_sensitive_file_names());
    tsrs_tsoptions::parse_config_file_text_to_json(path, key, text)
}

/// The texts of tsconfigs, for the errors in them.
struct ConfigTexts<'a>(&'a ConfigHost);

impl SourceTexts for ConfigTexts<'_> {
    fn source_text(&self, file: P<tsrs_ast::SourceFile>) -> Arc<SourceText> {
        let name = file.get().file_name();
        let text = self.0.fs.text(name).unwrap_or_else(|| file.get().text().to_string());
        Arc::new(SourceText::new(name, text))
    }

    /// [`OwnParsing::follow`] comes later.
    fn typescript_version(&self) -> TypeScriptVersion {
        (7, 0)
    }
}

/// `readAngularCompilerOptions`: the options of a tsconfig and of those that it extends.
///
/// `parents` are the files on the way here. TypeScript reports a circle (TS18000); upstream does
/// not get out of one.
fn read_angular_compiler_options(
    config_file: &str,
    config: &Object,
    file: Option<&ExtendedFile>,
    host: &ConfigHost,
    parents: &mut Vec<Path>,
    parsing: &mut OwnParsing,
) -> Object {
    let own = config
        .get("angularCompilerOptions")
        .or_else(|| config.get("bazelOptions")?.as_object()?.get("angularCompilerOptions"))
        .and_then(CompilerOptionsValue::as_object);

    let extends: Vec<&str> = match config.get("extends") {
        Some(CompilerOptionsValue::String(path)) if path.is_empty() => {
            parsing.has_empty_extends |= file.is_none();
            Vec::new()
        }
        Some(CompilerOptionsValue::String(path)) => vec![path],
        Some(CompilerOptionsValue::Array(paths)) => {
            paths.iter().filter_map(CompilerOptionsValue::as_str).collect()
        }
        Some(CompilerOptionsValue::StringArray(paths)) => {
            paths.iter().map(String::as_str).collect()
        }
        _ => Vec::new(),
    };
    let path = tspath::to_path(config_file, "", host.fs.use_case_sensitive_file_names());
    if parents.contains(&path) {
        return own.cloned().unwrap_or_default();
    }
    parents.push(path);
    let options = config.get("compilerOptions").and_then(CompilerOptionsValue::as_object);
    if let Some(options) = options {
        parsing.read(options, file);
    }
    let mut merged = Object::default();
    // Recursively merge extended configurations from base to leaf (left-to-right).
    for extended in extends {
        let mut read = |path: &str, parsing: &mut OwnParsing| {
            let config = read_config_file(path, host).ok()?;
            let key = tspath::to_path(path, "", host.fs.use_case_sensitive_file_names());
            let text = host.fs.text(path).unwrap_or_default();
            let file = ExtendedFile::new(path, key, &text);
            let config = config.as_object()?;
            Some(read_angular_compiler_options(path, config, Some(&file), host, parents, parsing))
        };
        let path = get_extended_config_path(config_file, extended, host);
        let of_typescript = get_extends_config_path(config_file, extended, host);
        let options = if path == of_typescript {
            path.and_then(|path| read(&path, parsing))
        } else {
            // Each takes its own options from the file that it finds.
            of_typescript.and_then(|path| read(&path, parsing));
            path.and_then(|path| read(&path, &mut OwnParsing::default()))
        };
        merged.extend(options.unwrap_or_default());
    }
    parents.pop();
    if let Some(options) = options {
        parsing.assign(options);
    }
    if let Some(own) = own {
        merged.extend(own.iter().map(|(name, value)| (name.clone(), value.clone())));
    }
    merged
}

/// `getExtendedConfigPath`.
fn get_extended_config_path(config_file: &str, extends: &str, host: &ConfigHost) -> Option<String> {
    find_extended_config(config_file, extends, host, |name| {
        // Upstream does not say that it looks for a tsconfig. So `exports` and `tsconfig` of a
        // package do not count, and neither does its `tsconfig.json` if it is not its `main`.
        let options = CompilerOptions {
            module_resolution: ModuleResolutionKind::BUNDLER,
            resolve_json_module: Tristate::True,
            resolve_package_json_exports: Tristate::False,
            resolve_package_json_imports: Tristate::False,
            ..CompilerOptions::default()
        };
        let resolver = new_resolver(ResolverOptions::new(host, P::new(options)));
        resolver.resolve_module_name(name, config_file, ModuleKind::COMMON_JS, None).unwrap().0
    })
}

/// `getExtendsConfigPath` of TypeScript.
fn get_extends_config_path(config_file: &str, extends: &str, host: &ConfigHost) -> Option<String> {
    find_extended_config(config_file, extends, host, |name| {
        tsrs_module::resolve_config(name, config_file, host)
    })
}

fn find_extended_config(
    config_file: &str,
    extends: &str,
    host: &ConfigHost,
    resolve: impl Fn(&str) -> P<ResolvedModule>,
) -> Option<String> {
    let extends = tspath::normalize_slashes(extends);
    [extends.clone(), format!("{extends}.json")].into_iter().find_map(|candidate| {
        if candidate.starts_with('.') || tspath::is_rooted_disk_path(&candidate) {
            let directory = tspath::get_directory_path(config_file);
            let path = tspath::get_normalized_absolute_path(&candidate, &directory);
            host.fs.file_exists(&path).then_some(path)
        } else {
            // Path isn't a rooted or relative path, resolve like a module.
            let resolved = resolve(&candidate);
            resolved.is_resolved().then(|| resolved.resolved_file_name.to_string())
        }
    })
}

/// `NgCompilerOptions` (`ngtsc/core/api/src/{public_options,options}.ts`): the options that decide
/// what is reported.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[expect(missing_docs, reason = "upstream's names")]
pub struct NgCompilerOptions {
    /// The version of Angular, if it is known; see [`Config::set_angular_version`].
    pub version: Option<AngularVersion>,
    /// What that version does like the newest one.
    pub changes: Changes,
    pub strict_templates: Option<bool>,
    pub full_template_type_check: Option<bool>,
    pub strict_input_types: Option<bool>,
    pub strict_input_access_modifiers: Option<bool>,
    pub strict_null_input_types: Option<bool>,
    pub strict_attribute_types: Option<bool>,
    pub strict_safe_navigation_types: Option<bool>,
    pub strict_dom_local_ref_types: Option<bool>,
    pub strict_output_event_types: Option<bool>,
    pub strict_dom_event_types: Option<bool>,
    pub strict_unclaimed_event_names: Option<bool>,
    pub strict_context_generics: Option<bool>,
    pub strict_literal_types: Option<bool>,
    pub strict_unknown_elements: Option<bool>,
    /// `strictNgTemplateTypes`.
    pub strict_ng_template_types: Option<bool>,
    pub strict_standalone: Option<bool>,
    pub strict_injection_parameters: Option<bool>,
    pub type_check_host_bindings: Option<bool>,
    pub preserve_whitespaces: Option<bool>,
    pub annotate_for_closure_compiler: Option<bool>,
    pub only_explicit_defer_dependency_imports: Option<bool>,
    pub generate_deep_reexports: Option<bool>,
    pub compile_non_exported_classes: Option<bool>,
    pub forbid_orphan_components: Option<bool>,
    pub emit_declaration_only: Option<bool>,
    pub experimental_allow_emit_declaration_only: Option<bool>,
    pub enable_template_type_checker: Option<bool>,
    pub enable_selectorless: Option<bool>,
    pub flat_module_out_file: Option<String>,
    pub compilation_mode: Option<String>,
    pub angular_core_version: Option<String>,
    pub extended_diagnostics: Option<ExtendedDiagnosticsOptions>,
}

/// `NgCompilerOptions.extendedDiagnostics`. The values are as the tsconfig has them; see
/// [`verify_compatible_type_check_options`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExtendedDiagnosticsOptions {
    /// The category of the checks that `checks` does not name.
    pub default_category: Option<String>,
    /// The categories of checks, by name.
    pub checks: Vec<(String, String)>,
}

/// What `${value}` prints.
fn template_string(value: &CompilerOptionsValue) -> String {
    match value {
        CompilerOptionsValue::String(text) => text.clone(),
        CompilerOptionsValue::Bool(value) => value.to_string(),
        CompilerOptionsValue::Float(value) => value.to_string(),
        CompilerOptionsValue::Int(value) => value.to_string(),
        CompilerOptionsValue::Null => "null".to_string(),
        CompilerOptionsValue::Array(values) => {
            values.iter().map(template_string).collect::<Vec<_>>().join(",")
        }
        CompilerOptionsValue::StringArray(values) => values.join(","),
        _ => "[object Object]".to_string(),
    }
}

/// `!!value`.
fn is_truthy(value: &CompilerOptionsValue) -> bool {
    match value {
        CompilerOptionsValue::Null => false,
        CompilerOptionsValue::Bool(value) => *value,
        CompilerOptionsValue::String(text) => !text.is_empty(),
        CompilerOptionsValue::Float(value) => *value != 0.0 && !value.is_nan(),
        CompilerOptionsValue::Int(value) => *value != 0,
        _ => true,
    }
}

impl NgCompilerOptions {
    fn from_json(options: &Object) -> Self {
        let flag = |name: &str| options.get(name).map(is_truthy);
        let text = |name: &str| {
            options.get(name).and_then(CompilerOptionsValue::as_str).map(str::to_string)
        };
        Self {
            version: None,
            changes: Changes::default(),
            strict_templates: flag("strictTemplates"),
            full_template_type_check: flag("fullTemplateTypeCheck"),
            strict_input_types: flag("strictInputTypes"),
            strict_input_access_modifiers: flag("strictInputAccessModifiers"),
            strict_null_input_types: flag("strictNullInputTypes"),
            strict_attribute_types: flag("strictAttributeTypes"),
            strict_safe_navigation_types: flag("strictSafeNavigationTypes"),
            strict_dom_local_ref_types: flag("strictDomLocalRefTypes"),
            strict_output_event_types: flag("strictOutputEventTypes"),
            strict_dom_event_types: flag("strictDomEventTypes"),
            strict_unclaimed_event_names: flag("strictUnclaimedEventNames"),
            strict_context_generics: flag("strictContextGenerics"),
            strict_literal_types: flag("strictLiteralTypes"),
            strict_unknown_elements: flag("strictUnknownElements"),
            strict_ng_template_types: flag("strictNgTemplateTypes"),
            strict_standalone: flag("strictStandalone"),
            strict_injection_parameters: flag("strictInjectionParameters"),
            type_check_host_bindings: flag("typeCheckHostBindings"),
            preserve_whitespaces: flag("preserveWhitespaces"),
            annotate_for_closure_compiler: flag("annotateForClosureCompiler"),
            only_explicit_defer_dependency_imports: flag("onlyExplicitDeferDependencyImports"),
            generate_deep_reexports: flag("generateDeepReexports"),
            compile_non_exported_classes: flag("compileNonExportedClasses"),
            forbid_orphan_components: flag("forbidOrphanComponents"),
            emit_declaration_only: flag("emitDeclarationOnly"),
            experimental_allow_emit_declaration_only: flag("_experimentalAllowEmitDeclarationOnly"),
            enable_template_type_checker: flag("_enableTemplateTypeChecker"),
            enable_selectorless: flag("_enableSelectorless"),
            flat_module_out_file: text("flatModuleOutFile"),
            compilation_mode: text("compilationMode"),
            angular_core_version: text("_angularCoreVersion"),
            extended_diagnostics: options.get("extendedDiagnostics").filter(|v| is_truthy(v)).map(
                |value| {
                    let value = value.as_object();
                    let checks = value.and_then(|value| value.get("checks")?.as_object());
                    ExtendedDiagnosticsOptions {
                        default_category: value
                            .and_then(|value| value.get("defaultCategory"))
                            .filter(|value| is_truthy(value))
                            .map(template_string),
                        checks: checks
                            .into_iter()
                            .flatten()
                            .map(|(name, value)| (name.clone(), template_string(value)))
                            .collect(),
                    }
                },
            ),
        }
    }

    /// strictTemplate is `true` by default. Explicit opt-out is required to disable strictness.
    pub fn is_strict_templates(&self) -> bool {
        self.strict_templates.unwrap_or(self.changes.has(Change::StrictTemplates))
    }

    /// `fullTemplateTypeCheck`: whether the bodies of templates are checked. As `strictTemplates` is
    /// a superset of the option of this name, the former implies the latter.
    fn is_full_template_type_check(&self) -> bool {
        self.is_strict_templates()
            || !self.changes.has(Change::NoFullTemplateTypeCheck)
                && self.full_template_type_check == Some(true)
    }

    /// `typeCheckHostBindings`
    pub fn checks_host_bindings(&self) -> bool {
        self.changes.has(Change::HostBindingTypeCheck)
            && self
                .type_check_host_bindings
                .unwrap_or(self.changes.has(Change::HostBindingTypeCheckByDefault))
    }

    /// `CompilationMode.LOCAL`: nobody looks into other files, so types and templates are not checked.
    pub fn is_local(&self) -> bool {
        self.compilation_mode.as_deref() == Some("experimental-local")
    }

    /// Whether the project is a library with one file for all that it exports.
    pub fn has_flat_module(&self) -> bool {
        self.flat_module_out_file.as_deref().is_some_and(|file| !file.is_empty())
    }

    /// The configured category of an extended diagnostic, by the name of its check.
    pub fn extended_diagnostic_category(&self, name: &str) -> Option<&str> {
        let options = self.extended_diagnostics.as_ref()?;
        options
            .checks
            .iter()
            .rev()
            .find(|(check, _)| check == name)
            .map(|(_, category)| category.as_str())
            .or(options.default_category.as_deref())
    }

    /// `getTypeCheckingConfig`.
    ///
    /// `use_inline_type_constructors` is whether blocks may be written into source files.
    pub fn type_checking_config(&self, use_inline_type_constructors: bool) -> TypeCheckingConfig {
        // Check whether the loaded version of `@angular/core` in the `ts.Program` supports
        // unwrapping writable signals for type-checking. Only Angular versions greater than 17.2
        // have the necessary symbols to type check signals in two-way bindings. We also allow
        // version 0.0.0 in case somebody is using Angular at head.
        let supports = |minimum| {
            self.angular_core_version
                .as_deref()
                .is_none_or(|version| core_version_supports_feature(version, minimum))
        };
        let severity = |name| match self.extended_diagnostic_category(name) {
            Some("error") => DiagnosticSeverity::Error,
            Some("suppress") => DiagnosticSeverity::Suppress,
            _ => DiagnosticSeverity::Warning,
        };
        let strict = self.is_strict_templates();
        let full = self.is_full_template_type_check();
        // First select a type-checking configuration, based on whether full template type-checking
        // is requested. Then apply explicitly configured strictness flags on top of the default
        // configuration based on "strictTemplates".
        let or_strict = |option: Option<bool>| option.unwrap_or(strict);
        TypeCheckingConfig {
            apply_template_context_guards: or_strict(self.strict_input_types),
            check_template_bodies: full,
            // Enable deep schema checking in "basic" template type-checking mode only if Closure
            // compilation is requested, which is a good proxy for "only in google3".
            always_check_schema_in_template_bodies: full
                || self.annotate_for_closure_compiler == Some(true),
            check_type_of_input_bindings: or_strict(self.strict_input_types),
            honor_access_modifiers_for_input_bindings: self
                .strict_input_access_modifiers
                .unwrap_or(false),
            check_control_flow_bodies: full,
            strict_null_input_bindings: or_strict(self.strict_null_input_types),
            check_type_of_attributes: or_strict(self.strict_attribute_types),
            // Even in full template type-checking mode, DOM binding checks are not quite ready
            // yet.
            check_type_of_dom_bindings: false,
            check_type_of_output_events: or_strict(self.strict_output_event_types),
            check_type_of_animation_events: or_strict(self.strict_output_event_types),
            check_type_of_dom_events: or_strict(self.strict_dom_event_types),
            check_unclaimed_event_names: self.strict_unclaimed_event_names == Some(true)
                && self.changes.has(Change::UnclaimedEventNames),
            check_unknown_elements: self.strict_unknown_elements == Some(true)
                && self.changes.has(Change::UnknownElementTypes),
            check_type_of_ng_template_bindings: self.strict_ng_template_types == Some(true)
                && self.changes.has(Change::NgTemplateTypes),
            bare_empty_arrays: true,
            check_type_of_dom_references: or_strict(self.strict_dom_local_ref_types),
            // Non-DOM references have the correct type in View Engine so there is no strictness
            // flag.
            check_type_of_non_dom_references: full,
            // Pipes are checked in View Engine so there is no strictness flag.
            check_type_of_pipes: full,
            strict_safe_navigation_types: or_strict(self.strict_safe_navigation_types),
            use_context_generic_type: or_strict(self.strict_context_generics),
            strict_literal_types: self.strict_literal_types.unwrap_or(full),
            enable_template_type_checker: self.enable_template_type_checker == Some(true),
            use_inline_type_constructors,
            control_flow_preventing_content_projection: severity(
                "controlFlowPreventingContentProjection",
            ),
            unused_standalone_imports: severity("unusedStandaloneImports"),
            allow_signals_in_two_way_bindings: supports((17, 2)),
            allow_dom_event_assertion: supports((20, 2)),
            changes: self.changes,
        }
    }
}

/// `coreVersionSupportsFeature`: whether a version is at least that minor version.
fn core_version_supports_feature(version: &str, minimum: (u32, u32)) -> bool {
    // A version of `0.0.0-PLACEHOLDER` usually means that core is at head so it supports all
    // features.
    if version == "0.0.0-PLACEHOLDER" {
        return true;
    }
    let (numbers, prerelease) = match version.split_once('-') {
        Some((numbers, _)) => (numbers, true),
        None => (version, false),
    };
    let mut parts = numbers.split(['.', '+']).map(|part| part.parse::<u32>().unwrap_or(0));
    let mut next = || parts.next().unwrap_or(0);
    let (major, minor, patch) = (next(), next(), next());
    // `>= 17.2.0-0` includes the prereleases of 17.2.0, `>= 20.2.0` does not include those of
    // 20.2.0.
    let excludes_prereleases = minimum == (20, 2);
    (major, minor) > minimum
        || (major, minor) == minimum && (patch > 0 || !prerelease || !excludes_prereleases)
}

const DIAGNOSTIC_CATEGORY_LABELS: [&str; 3] = ["warning", "error", "suppress"];

/// `verifyCompatibleTypeCheckOptions`, `verifyEmitDeclarationOnly` and the check of
/// `flatModuleOutFile` in `NgCompilerHost.wrap`: `constructionDiagnostics`.
///
/// If there are any, ngtsc runs neither the extended diagnostics nor the checks of
/// [`crate::template_semantics`] and [`crate::validation`].
pub fn verify_options(config: &Config) -> Vec<Diagnostic> {
    let options = &config.angular;
    let mut diagnostics = Vec::new();
    let mut error = |code, message: String| {
        diagnostics.push(Diagnostic::global(ng_error_code(code), Category::Error, message));
    };

    if options.has_flat_module() && find_flat_index_entry_point(config.file_names()).is_none() {
        error(
            code::CONFIG_FLAT_MODULE_NO_INDEX,
            "Angular compiler option \"flatModuleOutFile\" requires one and only one .ts file in the \"files\" field.".to_string(),
        );
    }

    if !options.changes.has(Change::NoFullTemplateTypeCheck)
        && options.full_template_type_check == Some(false)
        && options.is_strict_templates()
    {
        // The advice changed with the default.
        let advice = if options.changes.has(Change::StrictTemplates) {
            "Set \"strictTemplates\" to 'false'."
        } else {
            "Remove \"strictTemplates\" or set it to 'false'."
        };
        error(
            code::CONFIG_STRICT_TEMPLATES_IMPLIES_FULL_TEMPLATE_TYPECHECK,
            format!(
                "Angular compiler option \"strictTemplates\" is enabled, however \"fullTemplateTypeCheck\" is disabled.

Having the \"strictTemplates\" flag enabled implies that \"fullTemplateTypeCheck\" is also enabled, so
the latter can not be explicitly disabled.

One of the following actions is required:
1. Remove the \"fullTemplateTypeCheck\" option.
2. {advice}

More information about the template type checking compiler options can be found in the documentation:
{}/tools/cli/template-typecheck",
                doc_page_base_url(options.changes)
            ),
        );
    }

    if options.extended_diagnostics.is_some() && options.strict_templates == Some(false) {
        error(
            code::CONFIG_EXTENDED_DIAGNOSTICS_IMPLIES_STRICT_TEMPLATES,
            "Angular compiler option \"extendedDiagnostics\" is configured, however \"strictTemplates\" is disabled.

Using \"extendedDiagnostics\" requires that \"strictTemplates\" is also enabled.

One of the following actions is required:
1. Remove \"strictTemplates: false\" to enable it.
2. Remove \"extendedDiagnostics\" configuration to disable them."
                .to_string(),
        );
    }

    let labels = DIAGNOSTIC_CATEGORY_LABELS.join("\n");
    if let Some(extended) = &options.extended_diagnostics {
        if let Some(category) = &extended.default_category
            && !DIAGNOSTIC_CATEGORY_LABELS.contains(&category.as_str())
        {
            error(
                code::CONFIG_EXTENDED_DIAGNOSTICS_UNKNOWN_CATEGORY_LABEL,
                format!(
                    "Angular compiler option \"extendedDiagnostics.defaultCategory\" has an unknown diagnostic category: \"{category}\".

Allowed diagnostic categories are:
{labels}"
                ),
            );
        }
        for (name, category) in &extended.checks {
            if !extended::supported_diagnostic_names(options.changes).any(|it| it == name) {
                error(
                    code::CONFIG_EXTENDED_DIAGNOSTICS_UNKNOWN_CHECK,
                    format!(
                        "Angular compiler option \"extendedDiagnostics.checks\" has an unknown check: \"{name}\".

Allowed check names are:
{}",
                        extended::supported_diagnostic_names(options.changes)
                            .collect::<Vec<_>>().join("\n")
                    ),
                );
            }
            if !DIAGNOSTIC_CATEGORY_LABELS.contains(&category.as_str()) {
                error(
                    code::CONFIG_EXTENDED_DIAGNOSTICS_UNKNOWN_CATEGORY_LABEL,
                    format!(
                        "Angular compiler option \"extendedDiagnostics.checks['{name}']\" has an unknown diagnostic category: \"{category}\".

Allowed diagnostic categories are:
{labels}"
                    ),
                );
            }
        }
    }

    let emit_declaration_only = options
        .emit_declaration_only
        .unwrap_or_else(|| config.options.emit_declaration_only.is_true());
    if options.changes.has(Change::RejectsEmitDeclarationOnly)
        && emit_declaration_only
        && options.experimental_allow_emit_declaration_only != Some(true)
    {
        error(
            code::CONFIG_EMIT_DECLARATION_ONLY_UNSUPPORTED,
            "TS compiler option \"emitDeclarationOnly\" is not supported.".to_string(),
        );
    }
    diagnostics
}
