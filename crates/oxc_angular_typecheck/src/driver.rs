//! Checks a project as `ngc --noEmit` does, from its tsconfig to all that is reported.
//!
//! Ports `performCompilation` of `compiler-cli/src/perform_compile.ts`, and of `NgtscProgram`
//! (`ngtsc/program.ts`) and `NgCompiler` (`ngtsc/core/src/compiler.ts`) the order of the steps.
//!
//! ngtsc makes a program, analyzes its classes with the type checker of that program, and makes a
//! second program with the type-check files. Here `oxc_angular_project` analyzes the classes without
//! a type checker, so only the second program is ever checked.

use std::borrow::Cow;
use std::sync::Arc;
use std::time::{Duration, Instant};

use oxc_angular_compiler::AngularVersion;
use oxc_angular_project::host::{GlobalValue, Host};
use oxc_angular_project::options::Options as ProjectOptions;
use oxc_angular_project::project::Project;
use oxc_angular_project::registry::Registry;
use oxc_angular_project::scope::TypeCheckScopes;
use oxc_angular_tcb::api::TypeCheckingConfig;
use oxc_angular_tcb::ngtsc::context::InliningMode;
use oxc_angular_tcb::ngtsc::project::CheckOptions;
use tsrs_core::{CompilerOptions, Tristate};

use crate::compile::{Compilation, Stages};
use crate::config::{Config, NgCompilerOptions};
use crate::diagnostic::Diagnostic;
use crate::entry_point::ReferenceGraph;
use crate::extended::ExtendedTemplateChecker;
use crate::format::{FormatHost, exit_code};
use crate::host::ProgramHost;
use crate::overlay::Overlay;
use crate::project::check_sources;
use crate::session::{Session, on_workers};

/// What decides how a project is checked, besides its tsconfig.
#[derive(Clone, Debug, Default)]
pub struct DriverOptions {
    /// The number of type checkers, which work at the same time; `None` lets tsrs decide.
    pub checkers: Option<usize>,
    /// The version of Angular, if the tsconfig does not have it as `_angularCoreVersion`, which the
    /// Angular CLI sets. `None` is the newest.
    pub angular_version: Option<AngularVersion>,
    /// The documentation that messages link to; `None` is that of the version that this ports.
    pub doc_page_base_url: Option<String>,
    /// Takes a stylesheet that is not there as an empty one, for a project whose build makes them.
    pub allow_missing_styles: bool,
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

/// The files of the program, for `oxc_angular_project`.
struct ProjectHost {
    program: ProgramHost,
    allow_missing_styles: bool,
}

impl Host for ProjectHost {
    fn read(&self, path: &str) -> Option<Cow<'_, str>> {
        self.program.read(path)
    }

    fn exists(&self, path: &str) -> bool {
        let is_style = || {
            [".css", ".scss", ".sass", ".less"].iter().any(|extension| path.ends_with(extension))
        };
        self.program.exists(path) || self.allow_missing_styles && is_style()
    }

    fn resolve_module(&self, specifier: &str, from: &str) -> Option<String> {
        self.program.resolve_module(specifier, from)
    }

    fn global(&self, name: &str) -> Option<GlobalValue> {
        self.program.global(name)
    }
}

/// `NgtscProgram`: a project with all that has to be there before something can be reported.
pub struct NgProgram {
    session: Session,
    project: Project,
    options: DriverOptions,
    angular: NgCompilerOptions,
    removed_options: Vec<Diagnostic>,
    compilation: Compilation,
    times: Times,
}

/// What the steps after [`Session::open`] need of a [`Config`], which the session takes.
struct Parts {
    angular: NgCompilerOptions,
    removed_options: Vec<Diagnostic>,
    project: ProjectOptions,
    extended: ExtendedTemplateChecker,
    compilation: Compilation,
}

impl Parts {
    fn new(config: &Config, options: &DriverOptions) -> Self {
        let mut compilation = Compilation::new(config);
        if let Some(url) = &options.doc_page_base_url {
            compilation.doc_page_base_url.clone_from(url);
        }
        let angular = config.angular.clone();
        let angular_version = angular.angular_core_version.as_deref();
        let angular_version =
            angular_version.and_then(AngularVersion::parse).or(options.angular_version);
        let mut extended = ExtendedTemplateChecker::new(&angular, config.compiler_options().into())
            .for_version(angular_version);
        if let Some(url) = &options.doc_page_base_url {
            extended = extended.with_doc_page_base_url(url.as_str());
        }
        Self {
            project: config.project_options(angular_version),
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
    pub fn open(config: Config, overlay: &Arc<Overlay>, options: DriverOptions) -> Self {
        let parts = Parts::new(&config, &options);
        let started = Instant::now();
        let session = Session::open(config, Arc::clone(overlay), options.checkers);
        Self::analyze(session, parts, options, started.elapsed())
    }

    /// The program of another tsconfig, or of the same one after a change. A file is not parsed
    /// again if it is as it was.
    #[must_use]
    pub fn reconfigure(self, config: Config) -> Self {
        let Self { mut session, options, .. } = self;
        let parts = Parts::new(&config, &options);
        let started = Instant::now();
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
        let Parts { angular, removed_options, project, extended, mut compilation } = parts;
        let mut times = Times { program, ..Times::default() };
        let mut started = Instant::now();
        let mut lap = || std::mem::replace(&mut started, Instant::now()).elapsed();

        let sources: Vec<String> = session.source_files().map(str::to_string).collect();
        let host = ProjectHost {
            program: session.host(),
            allow_missing_styles: options.allow_missing_styles,
        };
        let project = on_workers(|| Project::open(Box::new(host), project, &sources));
        times.index = lap();

        make_check_files(&project, &angular, &extended, &mut compilation);
        times.check_files = lap();

        session.set_check_files(&compilation.check_files);
        times.check_program = lap();
        Self { session, project, options, angular, removed_options, compilation, times }
    }

    /// What each stage of `ngc` reports.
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

/// Makes the type-check files of all sources of a project.
fn make_check_files(
    project: &Project,
    angular: &NgCompilerOptions,
    extended: &ExtendedTemplateChecker,
    compilation: &mut Compilation,
) {
    let registry = Registry::new(project);
    let scopes = TypeCheckScopes::new(&registry);
    let doc_page_base_url = compilation.doc_page_base_url.clone();
    let version = project.options().angular_version;
    let config = TypeCheckingConfig {
        maps_arrow_function_parameters: version
            .is_none_or(|version| version.maps_arrow_function_parameters()),
        ..angular.type_checking_config(/* supports inline code */ false)
    };
    let options = CheckOptions {
        // A source is copied into its type-check file if it would have to have code in it.
        config: &config,
        inlining: InliningMode::CopySourceToTcb,
        type_check_host_bindings: angular.type_check_host_bindings != Some(false),
        doc_page_base_url: &doc_page_base_url,
        failed: None,
    };
    check_sources(&registry, &scopes, options, extended, project.sources(), compilation);
    if let Some((_, graph)) = &mut compilation.entry_point {
        *graph = ReferenceGraph::new(&registry);
    }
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
    let format_host = FormatHost::new(&config);
    let program = NgProgram::open(config, files, options);
    Compiled { diagnostics: program.stages().gather(), format_host }
}
